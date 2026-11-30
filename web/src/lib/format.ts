import type { FolderRole } from './graph';
import { locale, t } from './i18n';

const time = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit' });
const weekday = new Intl.DateTimeFormat(locale, { weekday: 'short' });
const dayMonth = new Intl.DateTimeFormat(locale, { day: 'numeric', month: 'short' });
const full = new Intl.DateTimeFormat(locale, { dateStyle: 'full', timeStyle: 'short' });
const longAgo = new Intl.DateTimeFormat(locale, { day: '2-digit', month: '2-digit', year: 'numeric' });

/** Time today, weekday this week, day and month this year, full date before. */
export function listDate(epochMs: number, now = new Date()): string {
	const date = new Date(epochMs);
	const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
	if (epochMs >= startOfToday) return time.format(date);
	if (epochMs >= startOfToday - 6 * 24 * 60 * 60 * 1000) return `${weekday.format(date)} ${time.format(date)}`;
	if (date.getFullYear() === now.getFullYear()) return dayMonth.format(date);
	return longAgo.format(date);
}

export function fullDate(epochMs: number): string {
	return full.format(new Date(epochMs));
}

export function initials(name: string): string {
	const words = name.replace(/[^\p{L}\p{N}\s]/gu, ' ').trim().split(/\s+/).filter(Boolean);
	if (words.length === 0) return '?';
	const first = words[0] ?? '';
	const last = words.length > 1 ? (words[words.length - 1] ?? '') : '';
	return (first.charAt(0) + last.charAt(0)).toUpperCase();
}

const roleNames: Record<FolderRole, string> = {
	inbox: t.folderInbox,
	drafts: t.folderDrafts,
	sentitems: t.folderSentitems,
	archive: t.folderArchive,
	junkemail: t.folderJunkemail,
	deleteditems: t.folderDeleteditems
};

export function folderLabel(role: FolderRole | null, name: string): string {
	return role ? roleNames[role] : name;
}
