<script lang="ts">
	import type { AccountInfo } from '@azure/msal-browser';
	import { liveQuery } from 'dexie';
	import { graphToken, signIn, signOut, startAuth } from '#lib/auth.ts';
	import FolderPane from '#lib/components/folder-pane.svelte';
	import ReadingPane from '#lib/components/reading-pane.svelte';
	import SignIn from '#lib/components/sign-in.svelte';
	import ThreadList from '#lib/components/thread-list.svelte';
	import { folderLabel } from '#lib/format.ts';
	import { setRead, type TokenSource } from '#lib/graph.ts';
	import { t } from '#lib/i18n.ts';
	import { openMailDatabase, type StoredFolder, type StoredMessage } from '#lib/store.ts';
	import { sortFolders, syncFolderMessages, syncFolders } from '#lib/sync.ts';

	/** The inbox and the open folder are checked this often, folders less. */
	const MESSAGE_POLL_MS = 15_000;
	const FOLDER_POLL_MS = 60_000;
	const LIST_LIMIT = 500;

	const db = openMailDatabase();

	let phase = $state<'starting' | 'signed-out' | 'signing-in' | 'ready'>('starting');
	let account = $state<AccountInfo | undefined>();
	let folders = $state<StoredFolder[]>([]);
	let messages = $state<StoredMessage[]>([]);
	let selectedFolderId = $state<string | undefined>();
	let selectedMessageId = $state<string | undefined>();
	let syncing = $state(false);
	let errorText = $state<string | undefined>();

	const token: TokenSource = () => {
		if (!account) return Promise.reject(new Error('Not signed in'));
		return graphToken(account);
	};

	const selectedFolder = $derived(folders.find((folder) => folder.id === selectedFolderId));
	const selectedMessage = $derived(messages.find((message) => message.id === selectedMessageId));
	const inboxId = $derived(folders.find((folder) => folder.role === 'inbox')?.id);

	function showError(error: unknown) {
		const detail = error instanceof Error ? error.message : String(error);
		errorText = `${t.errorPrefix} : ${detail}`;
	}

	$effect(() => {
		startAuth().then(
			(signedIn) => {
				account = signedIn;
				phase = signedIn ? 'ready' : 'signed-out';
			},
			(error: unknown) => {
				phase = 'signed-out';
				showError(error);
			}
		);
	});

	// Folders of the signed-in account, from the local copy.
	$effect(() => {
		const accountId = account?.homeAccountId;
		if (!accountId) return;
		const subscription = liveQuery(() => db.folders.where('accountId').equals(accountId).toArray()).subscribe({
			next: (rows) => (folders = sortFolders(rows)),
			error: showError
		});
		return () => subscription.unsubscribe();
	});

	// Open the inbox once the folders are known.
	$effect(() => {
		if (!selectedFolderId && inboxId) selectedFolderId = inboxId;
	});

	// Messages of the open folder, newest first, from the local copy.
	$effect(() => {
		const folderId = selectedFolderId;
		if (!folderId) return;
		const subscription = liveQuery(() =>
			db.messages
				.where('[folderId+receivedAt]')
				.between([folderId, -Infinity], [folderId, Infinity])
				.reverse()
				.limit(LIST_LIMIT)
				.toArray()
		).subscribe({ next: (rows) => (messages = rows), error: showError });
		return () => subscription.unsubscribe();
	});

	async function refreshFolders() {
		const accountId = account?.homeAccountId;
		if (!accountId) return;
		await syncFolders(db, token, accountId);
	}

	async function refreshMessages(folderIds: (string | undefined)[]) {
		const accountId = account?.homeAccountId;
		if (!accountId) return;
		const unique = [...new Set(folderIds.filter((id): id is string => id !== undefined))];
		if (unique.length === 0) return;
		syncing = true;
		try {
			// One folder after the other: Exchange runs few requests at once per mailbox.
			for (const folderId of unique) await syncFolderMessages(db, token, accountId, folderId);
		} finally {
			syncing = false;
		}
	}

	// Folder list now and every minute.
	$effect(() => {
		if (phase !== 'ready') return;
		const run = () => {
			refreshFolders().catch(showError);
		};
		run();
		const timer = setInterval(run, FOLDER_POLL_MS);
		return () => clearInterval(timer);
	});

	// Inbox and open folder now and every 15 s, and when the tab comes back.
	$effect(() => {
		if (phase !== 'ready') return;
		const targets = [inboxId, selectedFolderId];
		const run = () => {
			refreshMessages(targets).catch(showError);
		};
		run();
		const timer = setInterval(run, MESSAGE_POLL_MS);
		const onVisible = () => {
			if (document.visibilityState === 'visible') run();
		};
		document.addEventListener('visibilitychange', onVisible);
		return () => {
			clearInterval(timer);
			document.removeEventListener('visibilitychange', onVisible);
		};
	});

	async function openMessage(messageId: string) {
		selectedMessageId = messageId;
		const message = messages.find((candidate) => candidate.id === messageId);
		if (!message || message.isRead) return;
		await db.messages.update(messageId, { isRead: true });
		try {
			await setRead(token, messageId, true);
			const folder = selectedFolder;
			if (folder) await db.folders.update(folder.id, { unread: Math.max(0, folder.unread - 1) });
		} catch (error) {
			await db.messages.update(messageId, { isRead: false });
			showError(error);
		}
	}

	function openFolder(folderId: string) {
		selectedFolderId = folderId;
		selectedMessageId = undefined;
	}

	async function startSignIn() {
		phase = 'signing-in';
		try {
			await signIn();
		} catch (error) {
			phase = 'signed-out';
			showError(error);
		}
	}

	async function leave() {
		if (!account) return;
		try {
			await signOut(account);
			await db.delete();
			window.location.reload();
		} catch (error) {
			showError(error);
		}
	}
</script>

{#if errorText}
	<div
		class="fixed inset-x-0 top-0 z-10 flex items-center gap-3 bg-danger px-4 py-2 text-label text-white"
		role="alert"
	>
		<span class="flex-1">{errorText}</span>
		<button type="button" class="underline" onclick={() => (errorText = undefined)}>{t.dismiss}</button>
	</div>
{/if}

{#if phase === 'starting'}
	<p class="flex h-full items-center justify-center text-secondary text-ink-3">{t.starting}</p>
{:else if phase !== 'ready' || !account}
	<SignIn onsignin={startSignIn} busy={phase === 'signing-in'} />
{:else}
	<div class="flex h-full">
		<div class="hidden w-[180px] shrink-0 lg:block">
			<FolderPane
				{folders}
				selectedId={selectedFolderId}
				accountName={account.username}
				onselect={openFolder}
				onsignout={leave}
			/>
		</div>
		<div
			class={[
				'w-full shrink-0 border-r border-rule md:w-[400px]',
				selectedMessageId ? 'hidden md:block' : 'block'
			]}
		>
			<ThreadList
				{messages}
				selectedId={selectedMessageId}
				title={selectedFolder ? folderLabel(selectedFolder.role, selectedFolder.name) : ''}
				{syncing}
				onselect={(id: string) => {
					openMessage(id).catch(showError);
				}}
			/>
		</div>
		<div class={['min-w-0 flex-1', selectedMessageId ? 'block' : 'hidden md:block']}>
			<ReadingPane
				message={selectedMessage}
				{token}
				ownAddresses={[account.username]}
				onback={() => (selectedMessageId = undefined)}
				onerror={showError}
			/>
		</div>
	</div>
{/if}
