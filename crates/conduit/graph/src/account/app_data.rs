//! Application documents kept in the mailbox itself.
//!
//! Exchange has no settings store an application can call its own through
//! Graph, so the documents live where Outlook keeps its own roaming
//! settings: in the mailbox, out of the user's sight. One hidden top-level
//! mail folder holds one message per document. The message's subject is the
//! document's key and its plain-text body is the document, base64-encoded so
//! Exchange's body normalisation (line wrapping, trailing newline, charset
//! rewriting) cannot alter a byte of it.
//!
//! A set is find-then-write. Two clients creating the same key at the same
//! moment each file a message; the next read takes the most recently
//! modified one and the next set removes the others.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use conduit_types::{AccountError, AccountOperation};
use serde::Deserialize;
use serde_json::json;

use super::GraphAccount;
use super::graph_error::{GraphErrorContext, into_account_error};
use crate::error::GraphError;

/// Display name of the hidden folder. Hidden folders stay out of every
/// Outlook folder list; the name only shows in administrative tools.
const FOLDER_NAME: &str = "Courly";

/// Top-level folders read in one page when looking for the hidden one.
const FOLDER_PAGE: usize = 250;

/// Documents read in one page. The store holds a handful of them.
const DOCUMENT_PAGE: usize = 100;

/// Largest document stored (bytes). Graph takes a message of about 4 MB in
/// one request, and base64 grows the document by a third.
const MAX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;

const TEXT_BODY: &str = "outlook.body-content-type=\"text\"";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    is_hidden: bool,
}

#[derive(Debug, Deserialize)]
struct FolderPage {
    value: Vec<Folder>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<crate::origin::ProviderLink>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    id: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    last_modified_date_time: String,
    #[serde(default)]
    change_key: String,
    #[serde(rename = "@odata.etag")]
    etag: Option<String>,
    body: Option<DocumentBody>,
}

#[derive(Debug, Deserialize)]
struct DocumentBody {
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct DocumentPage {
    value: Vec<Document>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<crate::origin::ProviderLink>,
}

fn malformed(message: String) -> GraphError {
    GraphError::Json {
        message,
        body: None,
    }
}

/// The hidden folder's id, or `None` when no client has written yet.
async fn find_folder(account: &GraphAccount) -> Result<Option<String>, GraphError> {
    let prefix = account.client.api_path_prefix();
    let page: FolderPage = account
        .client
        .get_json(&format!(
            "{prefix}/mailFolders?includeHiddenFolders=true&$select=id,displayName,isHidden&$top={FOLDER_PAGE}"
        ))
        .await?;
    let found = page
        .value
        .into_iter()
        .find(|folder| folder.is_hidden && folder.display_name == FOLDER_NAME);
    match found {
        Some(folder) => Ok(Some(folder.id)),
        // Creating one now could file a second store beside the one a
        // later page holds.
        None if page.next_link.is_some() => Err(malformed(format!(
            "Graph mailFolders listing: more than {FOLDER_PAGE} top-level folders, the application folder cannot be told absent"
        ))),
        None => Ok(None),
    }
}

async fn create_folder(account: &GraphAccount) -> Result<String, GraphError> {
    let prefix = account.client.api_path_prefix();
    let folder: Folder = account
        .client
        .post(
            &format!("{prefix}/mailFolders"),
            &json!({ "displayName": FOLDER_NAME, "isHidden": true }),
        )
        .await?;
    if !folder.is_hidden {
        // A server that files it in plain sight would also fail to find it
        // again as the hidden store, and the next write would add another.
        account
            .client
            .delete(&format!(
                "{prefix}/mailFolders/{}",
                conduit_net::url::encode_path_component(&folder.id)
            ))
            .await?;
        return Err(malformed(
            "Graph mailFolders create: the server did not hide the application folder".to_owned(),
        ));
    }
    Ok(folder.id)
}

/// Restrict both the fields and the rows at the server. An incomplete
/// index is never returned, even if a later page fails.
async fn read_documents(
    account: &GraphAccount,
    folder: &str,
    keys: &[&str],
    body: bool,
) -> Result<Vec<Document>, GraphError> {
    let prefix = account.client.api_path_prefix();
    let fields = if body { "body" } else { "changeKey" };
    let filter = if keys.is_empty() {
        String::new()
    } else {
        let predicates = keys
            .iter()
            .map(|key| {
                format!(
                    "subject%20eq%20%27{}%27",
                    conduit_net::url::encode_query_value(&key.replace("'", "''"))
                )
            })
            .collect::<Vec<_>>()
            .join("%20or%20");
        format!("&$filter={predicates}")
    };
    let mut url = account.client.api_url(&format!(
        "{prefix}/mailFolders/{}/messages?$select=id,subject,lastModifiedDateTime,{fields}&$top={DOCUMENT_PAGE}{filter}",
        conduit_net::url::encode_path_component(folder)))?;
    let mut walk = crate::paging::PageWalk::new("application documents");
    let mut docs = Vec::new();
    loop {
        walk.enter(&url)?;
        let page: DocumentPage = account.client.get_prefer(&url, TEXT_BODY).await?;
        docs.extend(page.value);
        let Some(next) = account.client.admit_next(page.next_link.as_ref())? else {
            break;
        };
        url = next;
    }
    docs.sort_by(|a, b| {
        b.last_modified_date_time
            .cmp(&a.last_modified_date_time)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(docs)
}

async fn index(account: &GraphAccount) -> Result<BTreeMap<String, String>, GraphError> {
    let Some(folder) = find_folder(account).await? else {
        return Ok(BTreeMap::new());
    };
    let mut versions = BTreeMap::new();
    let mut cards = Vec::new();
    for doc in read_documents(account, &folder, &[], false).await? {
        if doc.subject == CARDS {
            cards.push(doc);
            continue;
        }
        if !doc.subject.is_empty() {
            versions.entry(doc.subject).or_insert_with(|| {
                format!(
                    "{}:{}:{}",
                    doc.id, doc.change_key, doc.last_modified_date_time
                )
            });
        }
    }
    if let Some(revision) = snapshot(CARDS, &cards) {
        versions.insert(CARDS.to_string(), revision);
    }
    Ok(versions)
}

/// Every message filed under `key`, most recently modified first.
async fn documents(
    account: &GraphAccount,
    folder: &str,
    key: &str,
    body: bool,
) -> Result<Vec<Document>, GraphError> {
    Ok(read_documents(account, folder, &[key], body)
        .await?
        .into_iter()
        .filter(|doc| doc.subject == key)
        .collect())
}

async fn list(
    account: &GraphAccount,
    keys: &[&str],
) -> Result<BTreeMap<String, String>, GraphError> {
    let Some(folder) = find_folder(account).await? else {
        return Ok(BTreeMap::new());
    };
    let docs = read_documents(account, &folder, keys, true).await?;
    let mut out = BTreeMap::new();
    for document in docs {
        if document.subject.is_empty()
            || (!keys.is_empty() && !keys.contains(&document.subject.as_str()))
            || out.contains_key(&document.subject)
        {
            continue;
        }
        let decoded = decode(&document)?;
        out.insert(document.subject, decoded);
    }
    Ok(out)
}

async fn selected(
    account: &GraphAccount,
    keys: &[String],
) -> Result<BTreeMap<String, String>, GraphError> {
    let mut docs = BTreeMap::new();
    for batch in keys.chunks(8) {
        let names = batch.iter().map(String::as_str).collect::<Vec<_>>();
        docs.extend(list(account, &names).await?);
    }
    Ok(docs)
}

fn decode(document: &Document) -> Result<String, GraphError> {
    let content = document
        .body
        .as_ref()
        .map(|body| body.content.as_str())
        .unwrap_or_default();
    let packed: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = BASE64.decode(packed).map_err(|e| {
        malformed(format!(
            "Graph application document {:?}: body is not base64: {e}",
            document.subject
        ))
    })?;
    String::from_utf8(bytes).map_err(|e| {
        malformed(format!(
            "Graph application document {:?}: not UTF-8: {e}",
            document.subject
        ))
    })
}

const CARDS: &str = "conversation-cards-v1";

// Concurrent first writes can leave two independent documents. Both revisions
// matter, even if Exchange returns the same modification time for each.
fn snapshot(key: &str, documents: &[Document]) -> Option<String> {
    let count = if key == CARDS { documents.len() } else { 1 };
    let versions: Vec<_> = documents
        .iter()
        .take(count)
        .map(|doc| {
            format!(
                "{}:{}:{}",
                doc.id, doc.change_key, doc.last_modified_date_time
            )
        })
        .collect();
    (!versions.is_empty()).then(|| versions.join("|"))
}

fn merged_cards(documents: &[Document]) -> Result<String, GraphError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Cards {
        entries: std::collections::BTreeMap<String, (u64, bool)>,
    }
    let mut entries = std::collections::BTreeMap::new();
    for doc in documents {
        let cards: Cards = serde_json::from_str(&decode(doc)?)
            .map_err(|_| malformed("Invalid conversation cards".into()))?;
        if cards.entries.len() > 8192 {
            return Err(malformed("Too many conversation cards".into()));
        }
        for (key, choice) in cards.entries {
            if key.len() != 64
                || !key.bytes().all(|byte| byte.is_ascii_hexdigit())
                || choice.0 > 253402300799999
            {
                return Err(malformed("Invalid conversation card".into()));
            }
            let previous = entries.entry(key).or_insert(choice);
            *previous = (*previous).max(choice);
        }
    }
    if entries.len() > 8192 {
        let mut order: Vec<_> = entries
            .iter()
            .map(|(key, (time, _))| (*time, key.clone()))
            .collect();
        order.sort_unstable();
        for (_, key) in order.into_iter().take(entries.len() - 8192) {
            entries.remove(&key);
        }
    }
    Ok(json!({ "entries": entries }).to_string())
}

async fn get(account: &GraphAccount, key: &str) -> Result<Option<String>, GraphError> {
    let Some(folder) = find_folder(account).await? else {
        return Ok(None);
    };
    let copies = documents(account, &folder, key, true).await?;
    if key == CARDS && copies.len() > 1 {
        return merged_cards(&copies).map(Some);
    }
    match copies.first() {
        Some(document) => decode(document).map(Some),
        None => Ok(None),
    }
}

async fn delete_document(account: &GraphAccount, id: &str) -> Result<(), GraphError> {
    let prefix = account.client.api_path_prefix();
    account
        .client
        .delete(&format!(
            "{prefix}/messages/{}",
            conduit_net::url::encode_path_component(id)
        ))
        .await
}

enum Condition<'a> {
    Any,
    Revision(Option<&'a str>),
}

async fn set(
    account: &GraphAccount,
    key: &str,
    value: Option<&str>,
    condition: Condition<'_>,
) -> Result<(), GraphError> {
    if let Some(value) = value
        && value.len() > MAX_DOCUMENT_BYTES
    {
        return Err(GraphError::Configuration {
            message: format!(
                "application document {key:?} is {} bytes, the mailbox store takes {MAX_DOCUMENT_BYTES}",
                value.len()
            ),
        });
    }
    let folder = match (find_folder(account).await?, value) {
        (Some(folder), _) => folder,
        (None, None) => return Ok(()),
        (None, Some(_)) => create_folder(account).await?,
    };
    let copies = documents(account, &folder, key, false).await?;
    let prefix = account.client.api_path_prefix();
    if let Condition::Revision(expected) = &condition {
        let observed = snapshot(key, &copies);
        if observed.as_deref() != *expected {
            return Err(malformed("Mailbox document changed during sync".to_owned()));
        }
    }
    let mut existing = copies.into_iter();
    let kept = existing.next();
    match (value, kept) {
        (Some(value), Some(document)) => {
            let path = format!(
                "{prefix}/messages/{}",
                conduit_net::url::encode_path_component(&document.id)
            );
            let body = json!({ "body": body_of(value) });
            match condition {
                Condition::Any => account.client.patch(&path, &body).await?,
                Condition::Revision(_) => {
                    let etag = document
                        .etag
                        .filter(|tag| !tag.is_empty())
                        .ok_or_else(|| malformed("Missing mailbox document ETag".to_owned()))?;
                    account.client.patch_if_match(&path, &etag, &body).await?;
                }
            }
        }
        (Some(value), None) => {
            account
                .client
                .post::<serde_json::Value, _>(
                    &format!(
                        "{prefix}/mailFolders/{}/messages",
                        conduit_net::url::encode_path_component(&folder)
                    ),
                    &json!({ "subject": key, "isRead": true, "body": body_of(value) }),
                )
                .await?;
        }
        (None, Some(document)) => delete_document(account, &document.id).await?,
        (None, None) => {}
    }
    // A concurrent client may still write to the other copy. Keep it
    // readable instead of deleting a revision we have not seen.
    if key == CARDS && value.is_some() {
        return Ok(());
    }
    // Copies a concurrent first write left behind.
    for duplicate in existing {
        delete_document(account, &duplicate.id).await?;
    }
    Ok(())
}

fn body_of(value: &str) -> serde_json::Value {
    json!({ "contentType": "text", "content": BASE64.encode(value) })
}

pub(crate) async fn app_data_get(
    account: GraphAccount,
    key: String,
) -> Result<Option<String>, AccountError> {
    get(&account, &key)
        .await
        .map_err(|e| into_account_error(e, GraphErrorContext::graph(AccountOperation::AppDataGet)))
}

pub(crate) async fn app_data_replace(
    account: GraphAccount,
    key: String,
    value: String,
    expected: Option<String>,
) -> Result<(), AccountError> {
    set(
        &account,
        &key,
        Some(&value),
        Condition::Revision(expected.as_deref()),
    )
    .await
    .map_err(|e| into_account_error(e, GraphErrorContext::graph(AccountOperation::AppDataSet)))
}

pub(crate) async fn app_data_set(
    account: GraphAccount,
    key: String,
    value: Option<String>,
) -> Result<(), AccountError> {
    set(&account, &key, value.as_deref(), Condition::Any)
        .await
        .map_err(|e| into_account_error(e, GraphErrorContext::graph(AccountOperation::AppDataSet)))
}

pub(crate) async fn app_data_list(
    account: GraphAccount,
) -> Result<BTreeMap<String, String>, AccountError> {
    list(&account, &[])
        .await
        .map_err(|e| into_account_error(e, GraphErrorContext::graph(AccountOperation::AppDataList)))
}

/// Read only document keys and opaque version tokens, never message bodies.
pub(crate) async fn app_data_index(
    account: GraphAccount,
) -> Result<BTreeMap<String, String>, AccountError> {
    index(&account)
        .await
        .map_err(|e| into_account_error(e, GraphErrorContext::graph(AccountOperation::AppDataList)))
}

/// Read only the requested document bodies, grouped into bounded batches.
pub(crate) async fn app_data_get_many(
    account: GraphAccount,
    keys: Vec<String>,
) -> Result<BTreeMap<String, String>, AccountError> {
    selected(&account, &keys)
        .await
        .map_err(|e| into_account_error(e, GraphErrorContext::graph(AccountOperation::AppDataList)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use conduit_net::test_support::{Canned, RequestSnapshot, ScriptedDispatch};
    use std::sync::Arc;

    fn scripted(steps: Vec<Canned>) -> (GraphAccount, Arc<ScriptedDispatch>) {
        use conduit_net::test_support::scripted_account;
        use conduit_net::{NetConfig, RetryPolicy, StaticTokenSource, TokenSource};

        let script = ScriptedDispatch::new(steps);
        let token_source: Arc<dyn TokenSource> = Arc::new(StaticTokenSource::new("token", None));
        let net = scripted_account(
            &script,
            NetConfig::default(),
            Vec::new(),
            Arc::clone(&token_source),
            RetryPolicy::disabled(),
        );
        let client = crate::client::GraphClient::with_account_net(
            net,
            "https://graph.contoso.test/v1.0",
            token_source,
        );
        let account =
            GraphAccount::new_for_tests(client, crate::account::PushMode::GraphSubscriptions);
        (account, script)
    }

    fn response(status: reqwest::StatusCode, body: serde_json::Value) -> Canned {
        Canned::Response {
            status,
            headers: reqwest::header::HeaderMap::new(),
            body: bytes::Bytes::from(body.to_string()),
        }
    }

    fn ok(body: serde_json::Value) -> Canned {
        response(reqwest::StatusCode::OK, body)
    }

    fn no_content() -> Canned {
        Canned::Response {
            status: reqwest::StatusCode::NO_CONTENT,
            headers: reqwest::header::HeaderMap::new(),
            body: bytes::Bytes::new(),
        }
    }

    fn folders_with_store() -> serde_json::Value {
        json!({ "value": [
            { "id": "inbox", "displayName": "Inbox", "isHidden": false },
            // A visible folder the user happened to name the same.
            { "id": "visible", "displayName": "Courly", "isHidden": false },
            { "id": "store", "displayName": "Courly", "isHidden": true },
        ] })
    }

    fn folders_without_store() -> serde_json::Value {
        json!({ "value": [{ "id": "inbox", "displayName": "Inbox", "isHidden": false }] })
    }

    fn document(id: &str, key: &str, modified: &str, value: &str) -> serde_json::Value {
        json!({
            "id": id,
            "subject": key,
            "lastModifiedDateTime": modified,
            "body": { "contentType": "text", "content": BASE64.encode(value) },
        })
    }

    fn body_json(request: &RequestSnapshot) -> serde_json::Value {
        serde_json::from_slice(request.body.as_ref().expect("request body")).expect("json body")
    }

    #[tokio::test]
    async fn a_mailbox_no_client_wrote_to_has_no_document_and_stays_untouched() {
        let (account, script) = scripted(vec![ok(folders_without_store())]);
        let value = app_data_get(account, "signatures".to_string())
            .await
            .expect("get succeeds");
        assert_eq!(value, None);
        let requests = script.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, reqwest::Method::GET);
        assert!(
            requests[0]
                .url
                .query()
                .is_some_and(|query| query.contains("includeHiddenFolders=true"))
        );
    }

    #[tokio::test]
    async fn first_card_edits_on_separate_devices_are_merged() {
        let left = "a".repeat(64);
        let right = "b".repeat(64);
        let first = json!({"entries":{&left:[1,true],&right:[2,true]}});
        let second = json!({"entries":{&left:[3,false]}});
        let (account, _) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({ "value": [
                document("old", CARDS, "2026-11-01T10:00:00Z", &first.to_string()),
                document("new", CARDS, "2026-11-02T10:00:00Z", &second.to_string())
            ]})),
        ]);
        let merged = app_data_get(account, CARDS.into()).await.unwrap().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["entries"][&left], json!([3, false]));
        assert_eq!(parsed["entries"][&right], json!([2, true]));
    }

    #[tokio::test]
    async fn get_reads_the_hidden_folder_and_the_newest_copy_of_the_key() {
        let wrapped = {
            // Exchange hands a long text body back wrapped and newline-ended.
            let packed = BASE64.encode("{\"v\":\"é new\"}");
            let (head, tail) = packed.split_at(6);
            format!("{head}\r\n{tail}\r\n")
        };
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({ "value": [
                document("old", "signatures", "2026-11-01T10:00:00Z", "{\"v\":\"old\"}"),
                document("other", "rules", "2026-11-20T10:00:00Z", "{}"),
                {
                    "id": "new",
                    "subject": "signatures",
                    "lastModifiedDateTime": "2026-11-27T09:00:00Z",
                    "body": { "contentType": "text", "content": wrapped },
                },
            ] })),
        ]);
        let value = app_data_get(account, "signatures".to_string())
            .await
            .expect("get succeeds");
        assert_eq!(value.as_deref(), Some("{\"v\":\"é new\"}"));
        let requests = script.requests();
        assert!(
            requests[1]
                .url
                .path()
                .ends_with("/mailFolders/store/messages")
        );
    }

    #[tokio::test]
    async fn the_first_set_creates_the_hidden_folder_then_the_document() {
        let (account, script) = scripted(vec![
            ok(folders_without_store()),
            response(
                reqwest::StatusCode::CREATED,
                json!({ "id": "store", "displayName": "Courly", "isHidden": true }),
            ),
            ok(json!({ "value": [] })),
            response(reqwest::StatusCode::CREATED, json!({ "id": "doc" })),
        ]);
        app_data_set(
            account,
            "signatures".to_string(),
            Some("{\"a\":1}".to_string()),
        )
        .await
        .expect("set succeeds");

        let requests = script.requests();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[1].method, reqwest::Method::POST);
        assert!(requests[1].url.path().ends_with("/mailFolders"));
        assert_eq!(
            body_json(&requests[1]),
            json!({ "displayName": "Courly", "isHidden": true })
        );
        assert_eq!(requests[3].method, reqwest::Method::POST);
        assert!(
            requests[3]
                .url
                .path()
                .ends_with("/mailFolders/store/messages")
        );
        assert_eq!(
            body_json(&requests[3]),
            json!({
                "subject": "signatures",
                "isRead": true,
                "body": { "contentType": "text", "content": BASE64.encode("{\"a\":1}") },
            })
        );
    }

    #[tokio::test]
    async fn a_server_that_does_not_hide_the_folder_gets_it_removed_and_no_document() {
        let (account, script) = scripted(vec![
            ok(folders_without_store()),
            response(
                reqwest::StatusCode::CREATED,
                json!({ "id": "plain", "displayName": "Courly" }),
            ),
            no_content(),
        ]);
        let error = app_data_set(account, "signatures".to_string(), Some("1".to_string()))
            .await
            .expect_err("a visible store is refused");
        assert_eq!(error.operation(), Some(AccountOperation::AppDataSet));
        let requests = script.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[2].method, reqwest::Method::DELETE);
        assert!(requests[2].url.path().ends_with("/mailFolders/plain"));
    }

    #[tokio::test]
    async fn a_document_too_large_for_one_request_is_refused_before_any_request() {
        let (account, script) = scripted(Vec::new());
        let value = "x".repeat(MAX_DOCUMENT_BYTES + 1);
        app_data_set(account, "signatures".to_string(), Some(value))
            .await
            .expect_err("an oversized document is refused");
        assert!(script.requests().is_empty());
    }

    #[tokio::test]
    async fn signature_writes_check_the_snapshot_then_send_if_match() {
        let listing = json!({ "value": [{
            "id": "item", "subject": "signatures", "changeKey": "revision",
            "@odata.etag": "W/\"revision\"", "lastModifiedDateTime": "now"
        }] });
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(listing.clone()),
            ok(folders_with_store()),
            ok(listing),
            no_content(),
        ]);
        app_data_replace(
            account.clone(),
            "signatures".into(),
            "stale".into(),
            Some("old".into()),
        )
        .await
        .expect_err("changed since initial read");
        assert_eq!(script.requests().len(), 2);
        app_data_replace(
            account,
            "signatures".into(),
            "new".into(),
            Some("item:revision:now".into()),
        )
        .await
        .expect("current revision");
        let requests = script.requests();
        assert_eq!(
            requests[4]
                .headers
                .get("if-match")
                .expect("conditional patch"),
            "W/\"revision\""
        );
    }

    #[tokio::test]
    async fn a_later_set_rewrites_the_newest_copy_and_removes_the_others() {
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({ "value": [
                document("old", "signatures", "2026-11-01T10:00:00Z", "1"),
                document("new", "signatures", "2026-11-27T09:00:00Z", "2"),
            ] })),
            no_content(),
            no_content(),
        ]);
        app_data_set(account, "signatures".to_string(), Some("3".to_string()))
            .await
            .expect("set succeeds");

        let requests = script.requests();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[2].method, reqwest::Method::PATCH);
        assert!(requests[2].url.path().ends_with("/messages/new"));
        assert_eq!(
            body_json(&requests[2]),
            json!({ "body": { "contentType": "text", "content": BASE64.encode("3") } })
        );
        assert_eq!(requests[3].method, reqwest::Method::DELETE);
        assert!(requests[3].url.path().ends_with("/messages/old"));
    }

    #[tokio::test]
    async fn clearing_a_key_deletes_its_document_and_never_creates_the_folder() {
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({ "value": [document("doc", "signatures", "2026-11-27T09:00:00Z", "1")] })),
            no_content(),
        ]);
        app_data_set(account, "signatures".to_string(), None)
            .await
            .expect("clear succeeds");
        let requests = script.requests();
        assert_eq!(requests[2].method, reqwest::Method::DELETE);
        assert!(requests[2].url.path().ends_with("/messages/doc"));

        let (account, script) = scripted(vec![ok(folders_without_store())]);
        app_data_set(account, "signatures".to_string(), None)
            .await
            .expect("clearing an absent store succeeds");
        assert_eq!(script.requests().len(), 1);
    }

    #[tokio::test]
    async fn a_folder_listing_that_does_not_fit_one_page_is_refused_not_guessed() {
        let (account, script) = scripted(vec![ok(json!({
            "value": [{ "id": "inbox", "displayName": "Inbox", "isHidden": false }],
            "@odata.nextLink": "https://graph.contoso.test/v1.0/me/mailFolders?$skip=250",
        }))]);
        let error = app_data_set(account, "signatures".to_string(), Some("1".to_string()))
            .await
            .expect_err("an unreadable listing must not create a second store");
        assert_eq!(error.operation(), Some(AccountOperation::AppDataSet));
        assert_eq!(script.requests().len(), 1);
    }

    #[tokio::test]
    async fn list_reads_every_key_in_one_folder_fetch_and_keeps_newest_per_key() {
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({ "value": [
                document("old-sig", "signatures", "2026-11-01T10:00:00Z", "old"),
                document("new-sig", "signatures", "2026-12-01T10:00:00Z", "new"),
                document("tpl", "templates", "2026-12-02T10:00:00Z", "{\"v\":1}"),
                document("blank", "", "2026-12-03T10:00:00Z", "ignored"),
            ] })),
        ]);
        let listed = app_data_list(account).await.expect("list succeeds");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed.get("signatures").map(String::as_str), Some("new"));
        assert_eq!(
            listed.get("templates").map(String::as_str),
            Some("{\"v\":1}")
        );
        assert_eq!(script.requests().len(), 2);
    }

    #[tokio::test]
    async fn list_on_absent_store_returns_empty_without_creating_folder() {
        let (account, script) = scripted(vec![ok(folders_without_store())]);
        let listed = app_data_list(account).await.expect("list succeeds");
        assert!(listed.is_empty());
        assert_eq!(script.requests().len(), 1);
    }

    #[tokio::test]
    async fn index_pages_without_bodies_and_get_limits_the_query_to_one_key() {
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({"value":[{"id":"one","subject":"a","changeKey":"1"}],
            "@odata.nextLink":"https://graph.contoso.test/v1.0/me/mailFolders/store/messages?$skip=100"})),
            ok(json!({"value":[{"id":"two","subject":"b","changeKey":"2"}]})),
            ok(folders_with_store()),
            ok(json!({"value":[document("two","b","now","new")]})),
        ]);
        let versions = app_data_index(account.clone()).await.expect("index");
        assert_eq!(versions.len(), 2);
        assert_eq!(
            app_data_get(account, "b".into())
                .await
                .expect("get")
                .as_deref(),
            Some("new")
        );
        let requests = script.requests();
        assert!(!requests[1].url.as_str().contains("body"));
        assert!(
            requests[4]
                .url
                .query_pairs()
                .any(|(k, v)| k == "$filter" && v == "subject eq 'b'")
        );
    }

    #[tokio::test]
    async fn batch_read_excludes_unrequested_bodies_and_empty_batches_are_local() {
        let (account, script) = scripted(vec![
            ok(folders_with_store()),
            ok(json!({"value":[
                document("1","a","now","1"),document("2","b","now","2"),document("3","c","now","3")
            ]})),
        ]);
        assert!(
            app_data_get_many(account.clone(), Vec::new())
                .await
                .expect("empty")
                .is_empty()
        );
        let docs = app_data_get_many(account, vec!["a".into(), "c".into()])
            .await
            .expect("batch");
        assert_eq!(docs.len(), 2);
        assert!(!docs.contains_key("b"));
        let requests = script.requests();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1]
                .url
                .query_pairs()
                .any(|(k, v)| k == "$filter" && v == "subject eq 'a' or subject eq 'c'")
        );
    }
}
