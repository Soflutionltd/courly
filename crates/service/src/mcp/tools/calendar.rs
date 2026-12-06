//! Calendar tools. Reading goes through the queries the calendar view runs
//! (visible calendars only, recurring series expanded); writing goes through
//! `cal_action.execute_plan`, the journaled queue the calendar's own Save
//! and Accept buttons use.
//!
//! An assistant may add an event to one of the user's calendars, without
//! attendees so nobody is notified, and answer an invitation, which tells
//! its organizer. It cannot change or delete an event, nor invite anyone.

use std::collections::HashMap;
use std::sync::Arc;

use db::db::queries_extra::agent::list_agent_accounts;
use db::db::queries_extra::calendars::{
    CalendarViewEvent, expand_view_events, get_calendar_event_sync, get_event_attendees_sync,
    load_calendars_for_sidebar_sync, load_view_event_rows_sync,
};
use db::db::types::DbCalendar;
use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use service_api::{
    CalendarActionPlan, CalendarActionPlanAck, CalendarActionWireOperation, OperationId, PlanId,
    RequestParams, RsvpResponse, WireCalendarEventInput, WireCalendarOperation, WireRsvpReply,
};

use super::mail::wait_for_plan;
use super::{ToolError, ToolResult, parse_args, read, require_account, service_request};
use crate::boot::BootSharedState;
use crate::mcp::policy::Access;

const DAY_SECS: i64 = 24 * 60 * 60;
/// The widest window `list_events` and `find_free_time` read at once.
const MAX_WINDOW_DAYS: i64 = 92;
/// The window read when the call names none.
const DEFAULT_WINDOW_DAYS: i64 = 7;
const DEFAULT_EVENT_LIMIT: usize = 100;
const MAX_EVENT_LIMIT: usize = 500;
const MAX_FREE_SLOTS: usize = 50;
/// The longest event an assistant may add.
const MAX_EVENT_DAYS: i64 = 14;
const MAX_TITLE_CHARS: usize = 255;
const MAX_LOCATION_CHARS: usize = 255;
const MAX_DESCRIPTION_CHARS: usize = 5_000;
const MAX_COMMENT_CHARS: usize = 2_000;
/// The longest description `get_event` returns.
const MAX_DESCRIPTION_OUT: usize = 20_000;
/// The id the calendar view gives each instance of a recurring series.
const OCCURRENCE_MARKER: &str = "__recur_";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListCalendarsArgs {
    account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListEventsArgs {
    account_id: Option<String>,
    calendar_id: Option<String>,
    start: Option<String>,
    end: Option<String>,
    query: Option<String>,
    #[serde(default)]
    invitations_only: bool,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetEventArgs {
    account_id: String,
    event_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FreeTimeArgs {
    account_id: Option<String>,
    duration_minutes: u32,
    start: Option<String>,
    end: Option<String>,
    day_start: Option<String>,
    day_end: Option<String>,
    #[serde(default)]
    include_weekends: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateEventArgs {
    account_id: String,
    calendar_id: Option<String>,
    title: String,
    start: String,
    end: Option<String>,
    #[serde(default)]
    all_day: bool,
    location: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Accept,
    Decline,
    Tentative,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RespondArgs {
    account_id: String,
    event_id: String,
    response: Answer,
    comment: Option<String>,
    notify_organizer: Option<bool>,
}

pub(super) fn check_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    match name {
        "create_event" => {
            parse_args::<CreateEventArgs>(args).and_then(|args| event_input(&args).map(drop))
        }
        "respond_to_invite" => {
            parse_args::<RespondArgs>(args).and_then(|args| reply_comment(&args).map(drop))
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

fn local_zone() -> TimeZone {
    TimeZone::system()
}

/// A timed instant as the agent reads it: RFC 3339 in the Mac's zone.
fn local_time(seconds: i64) -> String {
    Timestamp::from_second(seconds).map_or_else(
        |_| format!("@{seconds}"),
        |at| {
            at.to_zoned(local_zone())
                .strftime("%Y-%m-%dT%H:%M:%S%:z")
                .to_string()
        },
    )
}

/// The date an all-day bound stands for: all-day events are anchored at UTC
/// midnight.
fn utc_date(seconds: i64) -> String {
    Timestamp::from_second(seconds).map_or_else(
        |_| format!("@{seconds}"),
        |at| at.to_zoned(TimeZone::UTC).date().to_string(),
    )
}

/// `start` and `end` of an event: instants for a timed one, the first and
/// last day for an all-day one (its stored end is the day after).
fn event_span(start: i64, end: i64, all_day: bool) -> (String, String) {
    if all_day {
        (utc_date(start), utc_date((end - DAY_SECS).max(start)))
    } else {
        (local_time(start), local_time(end))
    }
}

fn local_seconds(date: Date, time: Time) -> Result<i64, ToolError> {
    local_zone()
        .to_zoned(date.to_datetime(time))
        .map(|zoned| zoned.timestamp().as_second())
        .map_err(|error| ToolError::rejected(format!("{date} {time}: {error}")))
}

fn utc_midnight(date: Date) -> Result<i64, ToolError> {
    TimeZone::UTC
        .to_zoned(date.to_datetime(Time::midnight()))
        .map(|zoned| zoned.timestamp().as_second())
        .map_err(|error| ToolError::rejected(format!("{date}: {error}")))
}

fn is_date_only(raw: &str) -> bool {
    !raw.contains('T') && !raw.contains(' ')
}

fn parse_date(raw: &str, field: &str) -> Result<Date, ToolError> {
    raw.trim()
        .parse::<Date>()
        .map_err(|_| ToolError::rejected(format!("{field}: expected a date such as 2026-12-03.")))
}

/// An instant: RFC 3339 with an offset, or a wall-clock time read in the
/// Mac's zone.
fn parse_instant(raw: &str, field: &str) -> Result<i64, ToolError> {
    let raw = raw.trim();
    if let Ok(at) = raw.parse::<Timestamp>() {
        return Ok(at.as_second());
    }
    let wall = raw.parse::<DateTime>().map_err(|_| {
        ToolError::rejected(format!(
            "{field}: expected a time such as 2026-12-03T14:00:00+01:00."
        ))
    })?;
    local_zone()
        .to_zoned(wall)
        .map(|zoned| zoned.timestamp().as_second())
        .map_err(|error| ToolError::rejected(format!("{field}: {error}")))
}

/// One bound of a reading window. A bare date is a whole local day, so an
/// end date includes that day.
fn window_bound(raw: &str, field: &str, is_end: bool) -> Result<i64, ToolError> {
    if !is_date_only(raw) {
        return parse_instant(raw, field);
    }
    let date = parse_date(raw, field)?;
    let date = if is_end {
        date.tomorrow()
            .map_err(|error| ToolError::rejected(format!("{field}: {error}")))?
    } else {
        date
    };
    local_seconds(date, Time::midnight())
}

/// The window a reading call covers: from now for a week by default, never
/// wider than `MAX_WINDOW_DAYS`.
fn window(start: Option<&str>, end: Option<&str>) -> Result<(i64, i64), ToolError> {
    let from = match start {
        Some(raw) => window_bound(raw, "start", false)?,
        None => Timestamp::now().as_second(),
    };
    let to = match end {
        Some(raw) => window_bound(raw, "end", true)?,
        None => from + DEFAULT_WINDOW_DAYS * DAY_SECS,
    };
    if to <= from {
        return Err(ToolError::rejected("end must come after start."));
    }
    if to - from > MAX_WINDOW_DAYS * DAY_SECS {
        return Err(ToolError::rejected(format!(
            "At most {MAX_WINDOW_DAYS} days per call."
        )));
    }
    Ok((from, to))
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// The database id of an event the view listed: an instance of a recurring
/// series carries the series' id plus its position.
fn stored_event_id(event_id: &str) -> &str {
    event_id
        .split_once(OCCURRENCE_MARKER)
        .map_or(event_id, |(series, _)| series)
}

/// Each account's address, lowercased, to tell an invitation from an event
/// the account organizes.
async fn account_addresses(
    boot_state: &Arc<BootSharedState>,
) -> Result<HashMap<String, String>, ToolError> {
    read(boot_state, |conn| {
        Ok(list_agent_accounts(conn)?
            .into_iter()
            .map(|account| (account.id, account.email.to_lowercase()))
            .collect())
    })
    .await
}

fn organized_by(organizer: Option<&str>, address: Option<&String>) -> bool {
    match (organizer, address) {
        (Some(organizer), Some(address)) => organizer.eq_ignore_ascii_case(address),
        _ => false,
    }
}

/// An invitation still waiting for the account's answer.
fn awaits_answer(event: &CalendarViewEvent, address: Option<&String>) -> bool {
    // Synced events store "needsaction", locally made ones "needs-action".
    matches!(
        event.rsvp_status.as_deref(),
        Some("needsaction" | "needs-action")
    ) && event.organizer_email.is_some()
        && !organized_by(event.organizer_email.as_deref(), address)
}

pub(super) async fn list_calendars(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
    access: &Access,
) -> ToolResult {
    let ListCalendarsArgs { account_id } = parse_args(args)?;
    let calendars = read(boot_state, load_calendars_for_sidebar_sync).await?;
    let listed: Vec<Value> = calendars
        .into_iter()
        .filter(|calendar| !access.is_hidden(&calendar.account_id))
        .filter(|calendar| {
            account_id
                .as_ref()
                .is_none_or(|id| *id == calendar.account_id)
        })
        .map(|calendar| {
            json!({
                "calendar_id": calendar.id,
                "account_id": calendar.account_id,
                "name": calendar.display_name,
                "primary": calendar.is_primary != 0,
                "default": calendar.is_default != 0,
                "can_add_events": calendar.can_edit != 0,
                "shown_in_courly": calendar.is_visible != 0,
            })
        })
        .collect();
    Ok(json!({ "calendars": listed }))
}

/// Every event and instance overlapping `[from, to)` on the calendars the
/// user shows, earliest first.
async fn events_between(
    boot_state: &Arc<BootSharedState>,
    from: i64,
    to: i64,
) -> Result<Vec<CalendarViewEvent>, ToolError> {
    let rows = read(boot_state, move |conn| {
        load_view_event_rows_sync(conn, from, to)
    })
    .await?;
    tokio::task::spawn_blocking(move || expand_view_events(rows, from, to))
        .await
        .map_err(|error| ToolError::failed(format!("expanding recurring events: {error}")))
}

pub(super) async fn list_events(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
    access: &Access,
) -> ToolResult {
    let ListEventsArgs {
        account_id,
        calendar_id,
        start,
        end,
        query,
        invitations_only,
        limit,
    } = parse_args(args)?;
    let (from, to) = window(start.as_deref(), end.as_deref())?;
    let limit = limit
        .unwrap_or(DEFAULT_EVENT_LIMIT)
        .clamp(1, MAX_EVENT_LIMIT);
    let needle = query
        .map(|query| query.trim().to_lowercase())
        .filter(|query| !query.is_empty());
    let addresses = account_addresses(boot_state).await?;
    let mut matching = events_between(boot_state, from, to)
        .await?
        .into_iter()
        .filter(|event| !access.is_hidden(&event.account_id))
        .filter(|event| account_id.as_ref().is_none_or(|id| *id == event.account_id))
        .filter(|event| {
            calendar_id
                .as_ref()
                .is_none_or(|id| event.calendar_id.as_ref() == Some(id))
        })
        .filter(|event| {
            needle.as_ref().is_none_or(|needle| {
                [
                    Some(&event.title),
                    event.location.as_ref(),
                    event.organizer_name.as_ref(),
                    event.organizer_email.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|text| text.to_lowercase().contains(needle.as_str()))
            })
        })
        .filter(|event| !invitations_only || awaits_answer(event, addresses.get(&event.account_id)))
        .peekable();
    let mut listed = Vec::new();
    while listed.len() < limit {
        let Some(event) = matching.next() else { break };
        let address = addresses.get(&event.account_id);
        let (starts, ends) = event_span(event.start_time, event.end_time, event.all_day);
        listed.push(json!({
            "event_id": stored_event_id(&event.id),
            "account_id": event.account_id,
            "calendar_id": event.calendar_id,
            "calendar": event.calendar_name,
            "title": event.title,
            "start": starts,
            "end": ends,
            "all_day": event.all_day,
            "location": event.location,
            "recurring": event.recurrence_rule.is_some() || event.id.contains(OCCURRENCE_MARKER),
            "organizer": event.organizer_email,
            "organized_by_account": organized_by(event.organizer_email.as_deref(), address),
            "my_response": event.rsvp_status,
            "awaits_my_answer": awaits_answer(&event, address),
            "show_as": event.availability,
        }));
    }
    Ok(json!({
        "from": local_time(from),
        "to": local_time(to),
        "events": listed,
        "truncated": matching.peek().is_some(),
    }))
}

pub(super) async fn get_event(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let GetEventArgs {
        account_id,
        event_id,
    } = parse_args(args)?;
    let address = require_account(boot_state, &account_id).await?;
    let id = stored_event_id(&event_id).to_string();
    let account = account_id.clone();
    let (event, attendees) = read(boot_state, move |conn| {
        let Some(event) = get_calendar_event_sync(conn, &id)? else {
            return Ok((None, Vec::new()));
        };
        let attendees = get_event_attendees_sync(conn, &account, &id)?;
        Ok((Some(event), attendees))
    })
    .await?;
    let event = event
        .filter(|event| event.account_id == account_id)
        .ok_or_else(|| ToolError::rejected("Unknown event on this account. Call list_events."))?;
    let all_day = event.is_all_day != 0;
    let (starts, ends) = event_span(event.start_time, event.end_time, all_day);
    let description = event.description.map(|text| {
        if text.chars().count() > MAX_DESCRIPTION_OUT {
            text.chars().take(MAX_DESCRIPTION_OUT).collect::<String>()
        } else {
            text
        }
    });
    let organized = organized_by(
        event.organizer_email.as_deref(),
        Some(&address.to_lowercase()),
    );
    Ok(json!({
        "event_id": event.id,
        "account_id": event.account_id,
        "calendar_id": event.calendar_id,
        "title": event.title.or(event.summary),
        "start": starts,
        "end": ends,
        "all_day": all_day,
        "timezone": event.timezone,
        "location": event.location,
        "description": description,
        "status": event.status,
        "recurrence_rule": event.recurrence_rule,
        "organizer": { "name": event.organizer_name, "email": event.organizer_email },
        "organized_by_account": organized,
        "my_response": event.rsvp_status,
        "show_as": event.availability,
        "attendees": attendees
            .into_iter()
            .map(|attendee| json!({
                "email": attendee.email,
                "name": attendee.name,
                "response": attendee.rsvp_status,
                "organizer": attendee.is_organizer != 0,
            }))
            .collect::<Vec<_>>(),
    }))
}

/// Whether an event keeps the user from being booked: a declined
/// invitation, an event shown as free and an all-day event that is only
/// informational (a holiday, a birthday) do not.
fn blocks_time(event: &CalendarViewEvent) -> bool {
    if event.rsvp_status.as_deref() == Some("declined") {
        return false;
    }
    let show_as = event.availability.as_deref().map(str::to_ascii_lowercase);
    if event.all_day {
        return matches!(show_as.as_deref(), Some("busy" | "out_of_office"));
    }
    show_as.as_deref() != Some("free")
}

/// Busy spans merged into disjoint, sorted ranges.
fn merge(mut spans: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// The gaps of at least `duration` seconds in `[from, to)` around `busy`.
fn gaps(from: i64, to: i64, busy: &[(i64, i64)], duration: i64) -> Vec<(i64, i64)> {
    let mut found = Vec::new();
    let mut cursor = from;
    for &(start, end) in busy {
        if end <= cursor {
            continue;
        }
        if start >= to {
            break;
        }
        if start - cursor >= duration {
            found.push((cursor, start));
        }
        cursor = cursor.max(end);
    }
    if to - cursor >= duration {
        found.push((cursor, to));
    }
    found
}

fn parse_clock(raw: Option<&str>, default: Time, field: &str) -> Result<Time, ToolError> {
    raw.map_or(Ok(default), |raw| {
        raw.trim()
            .parse::<Time>()
            .map_err(|_| ToolError::rejected(format!("{field}: expected a time such as 09:00.")))
    })
}

pub(super) async fn find_free_time(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
    access: &Access,
) -> ToolResult {
    let FreeTimeArgs {
        account_id,
        duration_minutes,
        start,
        end,
        day_start,
        day_end,
        include_weekends,
    } = parse_args(args)?;
    if !(5..=12 * 60).contains(&duration_minutes) {
        return Err(ToolError::rejected(
            "duration_minutes must be between 5 and 720.",
        ));
    }
    let duration = i64::from(duration_minutes) * 60;
    let opens = parse_clock(
        day_start.as_deref(),
        Time::constant(9, 0, 0, 0),
        "day_start",
    )?;
    let closes = parse_clock(day_end.as_deref(), Time::constant(18, 0, 0, 0), "day_end")?;
    if closes <= opens {
        return Err(ToolError::rejected("day_end must come after day_start."));
    }
    let (from, to) = window(start.as_deref(), end.as_deref())?;
    let busy = merge(
        events_between(boot_state, from, to)
            .await?
            .into_iter()
            .filter(|event| !access.is_hidden(&event.account_id))
            .filter(|event| account_id.as_ref().is_none_or(|id| *id == event.account_id))
            .filter(blocks_time)
            .map(|event| (event.start_time, event.end_time))
            .collect(),
    );
    let first_day = Timestamp::from_second(from)
        .map_err(|error| ToolError::rejected(format!("start: {error}")))?
        .to_zoned(local_zone())
        .date();
    let mut slots = Vec::new();
    let mut truncated = false;
    let mut day = first_day;
    for _ in 0..=MAX_WINDOW_DAYS {
        let day_from = local_seconds(day, opens)?.max(from);
        if local_seconds(day, Time::midnight())? >= to {
            break;
        }
        let weekend = matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
        let day_to = local_seconds(day, closes)?.min(to);
        if (include_weekends || !weekend) && day_to > day_from {
            for (gap_start, gap_end) in gaps(day_from, day_to, &busy, duration) {
                if slots.len() == MAX_FREE_SLOTS {
                    truncated = true;
                    break;
                }
                slots.push(json!({
                    "start": local_time(gap_start),
                    "end": local_time(gap_end),
                    "minutes": (gap_end - gap_start) / 60,
                }));
            }
        }
        if truncated {
            break;
        }
        day = day
            .tomorrow()
            .map_err(|error| ToolError::failed(error.to_string()))?;
    }
    Ok(json!({
        "from": local_time(from),
        "to": local_time(to),
        "timezone": local_zone().iana_name(),
        "free": slots,
        "truncated": truncated,
        "note": "Counts the calendars shown in Courly. Declined invitations, events shown \
                 as free and informational all-day events do not block time.",
    }))
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// The event `create_event` would add, checked before the call runs or
/// waits for approval.
fn event_input(args: &CreateEventArgs) -> Result<WireCalendarEventInput, ToolError> {
    let title = args.title.trim();
    if title.is_empty() {
        return Err(ToolError::rejected("title is empty."));
    }
    if title.contains(['\n', '\r']) || title.chars().count() > MAX_TITLE_CHARS {
        return Err(ToolError::rejected(format!(
            "title must be one line of at most {MAX_TITLE_CHARS} characters."
        )));
    }
    let location = args.location.as_deref().map(str::trim).unwrap_or_default();
    if location.chars().count() > MAX_LOCATION_CHARS {
        return Err(ToolError::rejected(format!(
            "location is limited to {MAX_LOCATION_CHARS} characters."
        )));
    }
    let description = args.description.as_deref().unwrap_or_default();
    if description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(ToolError::rejected(format!(
            "description is limited to {MAX_DESCRIPTION_CHARS} characters."
        )));
    }
    let (start_time, end_time) = if args.all_day {
        let first = parse_date(&args.start, "start")?;
        let last = match args.end.as_deref() {
            Some(raw) => parse_date(raw, "end")?,
            None => first,
        };
        if last < first {
            return Err(ToolError::rejected("end must not come before start."));
        }
        let after = last
            .tomorrow()
            .map_err(|error| ToolError::rejected(format!("end: {error}")))?;
        (utc_midnight(first)?, utc_midnight(after)?)
    } else {
        if is_date_only(&args.start) {
            return Err(ToolError::rejected(
                "start needs a time, such as 2026-12-03T14:00:00+01:00; set all_day for a \
                 whole day.",
            ));
        }
        let start = parse_instant(&args.start, "start")?;
        let end = match args.end.as_deref() {
            Some(raw) => parse_instant(raw, "end")?,
            None => return Err(ToolError::rejected("end is required for a timed event.")),
        };
        if end <= start {
            return Err(ToolError::rejected("end must come after start."));
        }
        (start, end)
    };
    if end_time - start_time > MAX_EVENT_DAYS * DAY_SECS {
        return Err(ToolError::rejected(format!(
            "An event lasts at most {MAX_EVENT_DAYS} days."
        )));
    }
    Ok(WireCalendarEventInput {
        title: title.to_string(),
        description: description.to_string(),
        location: location.to_string(),
        start_time,
        end_time,
        is_all_day: args.all_day,
        timezone: local_zone().iana_name().map(str::to_string),
        recurrence_rule: None,
        availability: None,
        visibility: None,
    })
}

/// The calendar an event goes on: the one named, else the account's
/// default, else its primary, else its first, among those it may add to.
fn pick_calendar(
    calendars: Vec<DbCalendar>,
    account_id: &str,
    wanted: Option<&str>,
) -> Result<DbCalendar, ToolError> {
    let mut own: Vec<DbCalendar> = calendars
        .into_iter()
        .filter(|calendar| calendar.account_id == account_id)
        .collect();
    if let Some(wanted) = wanted {
        let calendar = own
            .into_iter()
            .find(|calendar| calendar.id == wanted)
            .ok_or_else(|| {
                ToolError::rejected("Unknown calendar on this account. Call list_calendars.")
            })?;
        if calendar.can_edit == 0 {
            return Err(ToolError::rejected(
                "This calendar is read-only: events cannot be added to it.",
            ));
        }
        return Ok(calendar);
    }
    own.retain(|calendar| calendar.can_edit != 0);
    own.sort_by_key(|calendar| (calendar.is_default == 0, calendar.is_primary == 0));
    own.into_iter()
        .next()
        .ok_or_else(|| ToolError::rejected("This account has no calendar events can be added to."))
}

/// Journal a one-operation calendar plan and report how far it got.
async fn execute(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    operation: WireCalendarOperation,
) -> Result<(PlanId, &'static str, Option<Value>), ToolError> {
    let plan = CalendarActionPlan {
        plan_id: PlanId::new_v7(),
        operations: vec![CalendarActionWireOperation {
            operation_id: OperationId(0),
            account_id: account_id.to_string(),
            operation,
        }],
    };
    let ack: CalendarActionPlanAck =
        service_request(boot_state, RequestParams::CalActionExecutePlan { plan }).await?;
    if !ack.journaled {
        return Err(ToolError::failed(
            "The calendar service did not accept the change.",
        ));
    }
    let (status, summary) = wait_for_plan(boot_state, ack.plan_id).await?;
    Ok((ack.plan_id, status, summary))
}

pub(super) async fn create_event(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let args: CreateEventArgs = parse_args(args)?;
    let input = event_input(&args)?;
    require_account(boot_state, &args.account_id).await?;
    let calendars = read(boot_state, load_calendars_for_sidebar_sync).await?;
    let calendar = pick_calendar(calendars, &args.account_id, args.calendar_id.as_deref())?;
    let (starts, ends) = event_span(input.start_time, input.end_time, input.is_all_day);
    let title = input.title.clone();
    let (plan_id, status, summary) = execute(
        boot_state,
        &args.account_id,
        WireCalendarOperation::CreateEvent {
            calendar_remote_id: calendar.id.clone(),
            input,
        },
    )
    .await?;
    Ok(json!({
        "status": status,
        "plan_id": plan_id.to_string(),
        "account_id": args.account_id,
        "calendar_id": calendar.id,
        "calendar": calendar.display_name,
        "title": title,
        "start": starts,
        "end": ends,
        "all_day": args.all_day,
        "summary": summary,
        "message": "Added to the user's calendar, without attendees: nobody was notified.",
    }))
}

fn reply_comment(args: &RespondArgs) -> Result<Option<String>, ToolError> {
    let comment = args
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|comment| !comment.is_empty());
    if comment.is_some_and(|comment| comment.chars().count() > MAX_COMMENT_CHARS) {
        return Err(ToolError::rejected(format!(
            "comment is limited to {MAX_COMMENT_CHARS} characters."
        )));
    }
    Ok(comment.map(str::to_string))
}

pub(super) async fn respond_to_invite(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let args: RespondArgs = parse_args(args)?;
    let comment = reply_comment(&args)?;
    let address = require_account(boot_state, &args.account_id).await?;
    let id = stored_event_id(&args.event_id).to_string();
    let lookup = id.clone();
    let event = read(boot_state, move |conn| {
        get_calendar_event_sync(conn, &lookup)
    })
    .await?
    .filter(|event| event.account_id == args.account_id)
    .ok_or_else(|| ToolError::rejected("Unknown event on this account. Call list_events."))?;
    let Some(organizer) = event.organizer_email.clone() else {
        return Err(ToolError::rejected(
            "This event is not an invitation: it has no organizer to answer.",
        ));
    };
    if organizer.eq_ignore_ascii_case(&address) {
        return Err(ToolError::rejected(
            "The account organizes this event: there is no invitation to answer.",
        ));
    }
    if event.remote_event_id.is_none() {
        return Err(ToolError::rejected(
            "This event has not reached the server yet. Retry after the next sync.",
        ));
    }
    let response = match args.response {
        Answer::Accept => RsvpResponse::Accepted,
        Answer::Decline => RsvpResponse::Declined,
        Answer::Tentative => RsvpResponse::Tentative,
    };
    let notify = args.notify_organizer.unwrap_or(true);
    let (plan_id, status, summary) = execute(
        boot_state,
        &args.account_id,
        WireCalendarOperation::RsvpEvent {
            event_id: id.clone(),
            response,
            reply: WireRsvpReply {
                comment,
                send_response: notify,
                proposed_start: None,
                proposed_end: None,
            },
        },
    )
    .await?;
    Ok(json!({
        "status": status,
        "plan_id": plan_id.to_string(),
        "account_id": args.account_id,
        "event_id": id,
        "title": event.title.or(event.summary),
        "response": response,
        "organizer": organizer,
        "organizer_notified": notify,
        "summary": summary,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(args: &Value) -> Result<WireCalendarEventInput, ToolError> {
        parse_args::<CreateEventArgs>(args.as_object().expect("object"))
            .and_then(|args| event_input(&args))
    }

    #[test]
    fn an_occurrence_answers_for_its_series() {
        assert_eq!(stored_event_id("abc__recur_12"), "abc");
        assert_eq!(stored_event_id("abc"), "abc");
    }

    #[test]
    fn an_all_day_event_spans_whole_utc_days_with_an_exclusive_end() {
        let input = create(&json!({
            "account_id": "a",
            "title": "Off",
            "start": "2026-12-24",
            "end": "2026-12-25",
            "all_day": true,
        }))
        .expect("valid");
        assert_eq!(input.end_time - input.start_time, 2 * DAY_SECS);
        assert_eq!(utc_date(input.start_time), "2026-12-24");
        assert_eq!(
            event_span(input.start_time, input.end_time, true),
            ("2026-12-24".to_string(), "2026-12-25".to_string())
        );
    }

    #[test]
    fn a_timed_event_keeps_its_offset() {
        let input = create(&json!({
            "account_id": "a",
            "title": "Call",
            "start": "2026-12-03T14:00:00+01:00",
            "end": "2026-12-03T14:30:00+01:00",
        }))
        .expect("valid");
        assert_eq!(input.end_time - input.start_time, 30 * 60);
        assert!(!input.is_all_day);
        assert!(input.recurrence_rule.is_none());
    }

    #[test]
    fn unsafe_events_are_refused_before_they_wait() {
        let base = |overrides: Value| {
            let mut args = json!({
                "account_id": "a",
                "title": "Call",
                "start": "2026-12-03T14:00:00+01:00",
                "end": "2026-12-03T15:00:00+01:00",
            });
            if let (Some(args), Some(extra)) = (args.as_object_mut(), overrides.as_object()) {
                args.extend(extra.clone());
            }
            create(&args)
        };
        assert!(base(json!({})).is_ok());
        assert!(base(json!({ "title": "two\nlines" })).is_err());
        assert!(base(json!({ "title": " " })).is_err());
        assert!(base(json!({ "end": "2026-12-03T13:00:00+01:00" })).is_err());
        assert!(base(json!({ "end": "2026-12-30T13:00:00+01:00" })).is_err());
        assert!(base(json!({ "start": "2026-12-03" })).is_err());
        assert!(base(json!({ "attendees": ["eve@example.net"] })).is_err());
    }

    #[test]
    fn free_time_skips_busy_spans_and_short_gaps() {
        let busy = merge(vec![(30, 60), (50, 90), (100, 105)]);
        assert_eq!(busy, vec![(30, 90), (100, 105)]);
        assert_eq!(gaps(0, 200, &busy, 20), vec![(0, 30), (105, 200)]);
        assert_eq!(gaps(0, 200, &busy, 5), vec![(0, 30), (90, 100), (105, 200)]);
    }

    fn event(all_day: bool, show_as: Option<&str>, response: Option<&str>) -> CalendarViewEvent {
        CalendarViewEvent {
            id: "e".into(),
            title: "t".into(),
            start_time: 0,
            end_time: 60,
            all_day,
            color: String::new(),
            calendar_name: None,
            location: None,
            recurrence_rule: None,
            calendar_id: None,
            account_id: "a".into(),
            organizer_name: None,
            organizer_email: Some("boss@example.org".into()),
            rsvp_status: response.map(str::to_string),
            description: None,
            availability: show_as.map(str::to_string),
            visibility: None,
            timezone: None,
            uid: None,
            recurrence_id_canonical: None,
        }
    }

    #[test]
    fn only_real_commitments_block_time() {
        assert!(blocks_time(&event(false, None, None)));
        assert!(blocks_time(&event(false, Some("busy"), Some("accepted"))));
        assert!(!blocks_time(&event(false, Some("free"), None)));
        assert!(!blocks_time(&event(false, None, Some("declined"))));
        assert!(!blocks_time(&event(true, None, None)));
        assert!(blocks_time(&event(true, Some("out_of_office"), None)));
    }

    #[test]
    fn an_invitation_is_one_the_account_did_not_send() {
        let mine = "me@example.org".to_string();
        assert!(awaits_answer(
            &event(false, None, Some("needsaction")),
            Some(&mine)
        ));
        let boss = "boss@example.org".to_string();
        assert!(!awaits_answer(
            &event(false, None, Some("needsaction")),
            Some(&boss)
        ));
        assert!(!awaits_answer(
            &event(false, None, Some("accepted")),
            Some(&mine)
        ));
        assert!(awaits_answer(
            &event(false, None, Some("needs-action")),
            Some(&mine)
        ));
    }

    #[test]
    fn the_default_editable_calendar_is_picked() {
        let calendar = |id: &str, default: i64, primary: i64, can_edit: i64| DbCalendar {
            id: id.into(),
            account_id: "a".into(),
            provider: "graph".into(),
            remote_id: id.into(),
            display_name: None,
            color: None,
            is_primary: primary,
            is_visible: 1,
            sync_token: None,
            ctag: None,
            created_at: 0,
            updated_at: 0,
            sort_order: 0,
            is_default: default,
            provider_id: None,
            can_edit,
        };
        let all = vec![
            calendar("holidays", 1, 0, 0),
            calendar("work", 0, 1, 1),
            calendar("team", 1, 0, 1),
        ];
        assert_eq!(
            pick_calendar(all.clone(), "a", None).expect("one").id,
            "team"
        );
        assert!(pick_calendar(all.clone(), "a", Some("holidays")).is_err());
        assert!(pick_calendar(all.clone(), "b", None).is_err());
        assert_eq!(
            pick_calendar(all, "a", Some("work")).expect("named").id,
            "work"
        );
    }

    #[test]
    fn a_window_is_bounded() {
        assert!(window(Some("2026-12-01"), Some("2026-12-31")).is_ok());
        assert!(window(Some("2026-01-01"), Some("2026-12-31")).is_err());
        assert!(window(Some("2026-12-31"), Some("2026-12-01")).is_err());
    }
}
