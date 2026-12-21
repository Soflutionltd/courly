import { setCategory } from './conversation-state';
import { writePin } from './pins';
import type { TokenSource } from './graph';
import type { MailDatabase, StoredMessage } from './store';
import { t } from './i18n';

export async function queueChange(db: MailDatabase, token: TokenSource, message: StoredMessage, enabled: boolean, category?: string) {
	const {accountId,id,conversationId} = message;
	const key = JSON.stringify([accountId,conversationId || id,category]);
	await db.changes.put({key,accountId,id,conversationId,category,enabled,revision:crypto.randomUUID()});
	await flushChanges(db, token, accountId);
}

async function drain(db: MailDatabase, token: TokenSource, accountId: string) {
	const failures: unknown[] = [];
	for (const item of await db.changes.where('accountId').equals(accountId).toArray()) {
		try {
			if (item.category === undefined) await writePin(token,item,item.enabled);
			else await setCategory(token,item,item.category,item.enabled);
			await db.transaction('rw',db.changes,async () => {
				if ((await db.changes.get(item.key))?.revision === item.revision) await db.changes.delete(item.key);
			});
		} catch (error) {
			failures.push(error);
		}
	}
	if (failures.length) throw new AggregateError(failures,t.changePending);
}

const running = new Map<string,Promise<void>>();
export async function flushChanges(db: MailDatabase, token: TokenSource, accountId: string) {
	const key = JSON.stringify([db.name,accountId]);
	const previous = running.get(key);
	const task = (previous ?? Promise.resolve()).then(() => drain(db,token,accountId), () => drain(db,token,accountId));
	running.set(key,task);
	try {
		await task;
	} finally {
		if (running.get(key) === task) running.delete(key);
	}
}
