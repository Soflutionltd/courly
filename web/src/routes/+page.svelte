<script lang="ts">
	import { SquarePen } from '@lucide/svelte';
	import { SvelteSet } from 'svelte/reactivity'; import { liveQuery } from 'dexie';
	import { graphToken, signIn, signOut, startAuth, type MailAccount } from '#lib/auth.ts';
	import Compose from '#lib/components/compose.svelte';
	import FolderPane from '#lib/components/folder-pane.svelte';
	import ReadingPane from '#lib/components/reading-pane.svelte';
	import SignIn from '#lib/components/sign-in.svelte';
	import ThreadList from '#lib/components/thread-list.svelte';
	import TopBar from '#lib/components/top-bar.svelte';
	import { folderLabel } from '#lib/format.ts';
	import {
		answerMessage,
		moveMessage,
		searchMessages, messagesFromSender,
		sendMail,
		setRead,
		type AnswerKind,
		type ReplyAttempt,
		type GraphMessageDetail,
		type OutgoingMail,
		type TokenSource
	} from '#lib/graph.ts';
	import { t } from '#lib/i18n.ts';
	import { folderWithPins, pinKey, readPins } from '#lib/pins.ts';
	import { queueChange, flushChanges } from '#lib/pending-changes.ts';
	import { composeStart, type ComposeStart } from '#lib/recipients.ts';
	import { openMailDatabase, type StoredFolder, type StoredMessage } from '#lib/store.ts';
	import { mergeMessage, sortFolders, syncFolderMessages, syncFolders } from '#lib/sync.ts';

	/** The inbox and the open folder are checked this often, folders less. */
	const MESSAGE_POLL_MS = 15_000;
	const FOLDER_POLL_MS = 60_000;
	const LIST_LIMIT = 500;
	/** How long a confirmation stays on screen. */
	const NOTICE_MS = 4_000;

	const db = openMailDatabase();

	let phase = $state<'starting' | 'signed-out' | 'signing-in' | 'ready'>('starting');
	let account = $state<MailAccount | undefined>();
	let folders = $state<StoredFolder[]>([]);
	let messages = $state<StoredMessage[]>([]);
	let pins = $state<StoredMessage[]>([]);
	let pinOwner = $state<string>();
	let savingPin = $state(false);
	let pinRevision = 0;
	let pollingPins = false;
	const pinnedKeys = $derived(new Set(pins.map(pinKey)));
	let selectedFolderId = $state<string | undefined>();
	// Keep an older pin readable until the reader closes it, even after remote unpin.
	let opened = $state<StoredMessage>();
	let selectedMessageId = $state<string | undefined>();
	let syncing = $state(false);
	let errorText = $state<string | undefined>();
	let notice = $state<string | undefined>();

	/** The search on screen: its text, and what it found once it has answered. */
	let searchQuery = $state('');
	let searchResults = $state<StoredMessage[] | undefined>();
	let searching = $state(false);
	let searchRun = 0;

	type Composing = {
		/** Changes with each window, so a new one never inherits typed text. */
		key: number;
		title: string;
		start: ComposeStart;
		/** The message being answered or forwarded; absent for a new one. */
		answer?: { id: string; kind: AnswerKind } & ReplyAttempt;
	};
	let composing = $state<Composing | undefined>();
	let composeCount = 0;

	const token: TokenSource = () => {
		if (!account) return Promise.reject(new Error('Not signed in'));
		return graphToken(account);
	};

	const selectedFolder = $derived(folders.find((folder) => folder.id === selectedFolderId));
	const inboxId = $derived(folders.find((folder) => folder.role === 'inbox')?.id);
	const inSearch = $derived(searchQuery !== '');
	/** What the list shows: the search when there is one, else the open folder. */
	const listed = $derived(inSearch ? (searchResults ?? []) :
		folderWithPins(messages, pins, account?.mailboxId ?? '', selectedFolderId ?? '', opened?.id === selectedMessageId ? opened : undefined));
	const selectedIndex = $derived(listed.findIndex((message) => message.id === selectedMessageId));
	const selectedMessage = $derived(selectedIndex >= 0 ? listed[selectedIndex] : undefined);
	const listTitle = $derived(
		inSearch
			? t.searchResults(searchQuery)
			: selectedFolder
				? folderLabel(selectedFolder.role, selectedFolder.name)
				: ''
	);
	const listBusy = $derived(inSearch ? (searching ? t.searching : undefined) : syncing ? t.syncing : undefined);

	function showError(error: unknown) {
		const detail = error instanceof Error ? error.message : String(error);
		errorText = `${t.errorPrefix} : ${detail}`;
	}

	// A confirmation goes away on its own.
	$effect(() => {
		if (!notice) return;
		const timer = setTimeout(() => (notice = undefined), NOTICE_MS);
		return () => clearTimeout(timer);
	});

	let pairing = $state<{ platform: string; prefix: string; checksum: string; expires: number }>();
	let proof = $state('');
	let approving = $state(false);
	const pairingKey = 'courly-pair';
	function dismissPairing() {
		sessionStorage.removeItem(pairingKey);
		pairing = undefined;
		proof = '';
	}
	async function authorizeDevice(event: SubmitEvent) {
		event.preventDefault();
		if (!pairing || approving || !account) return;
		approving = true;
		try {
			if (pairing.expires < Date.now()) throw new Error(t.deviceError);
			const response = await fetch('/api/courly/authorize', {
				method: 'POST', redirect: 'error',
				headers: { 'Content-Type': 'application/json' },
				body: JSON.stringify({ checksum: pairing.checksum, device: pairing.prefix + proof.toLowerCase(), platform: pairing.platform, identity: account.username })
			});
			if (!response.ok) throw new Error(t.deviceError);
			notice = t.deviceDone;
		} catch {
			showError(new Error(t.deviceError));
		} finally {
			approving = false;
			dismissPairing();
		}
	}

	$effect(() => {
		const fragment = location.hash;
		if (fragment.startsWith('#pair/')) {
			history.replaceState(history.state, '', location.pathname + location.search);
			sessionStorage.setItem(pairingKey, fragment + '/' + String(Date.now() + 300000));
		}
		const match = /^#pair\/(Mac|iPhone|iPad|Android|Windows|Linux)\/([0-9a-f]{58})([0-9a-f]{16})\/(\d{13})$/.exec(sessionStorage.getItem(pairingKey) ?? '');
		if (match && Number(match[4]) > Date.now()) pairing = { platform:match[1], prefix:match[2], checksum:match[3], expires:Number(match[4]) };
		else sessionStorage.removeItem(pairingKey);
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
		const accountId = account?.mailboxId;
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

	function pinToken(owner: MailAccount): TokenSource {
		return async () => {
			const access = await graphToken(owner);
			if (account?.id !== owner.id || phase !== 'ready') throw new Error(t.pinAccountChanged);
			return access;
		};
	}

	async function refreshPins(owner: MailAccount) {
		const revision = ++pinRevision;
		const rows = await readPins(pinToken(owner), owner.mailboxId);
		if (revision !== pinRevision || account?.id !== owner.id) return;
		pins = rows;
		pinOwner = owner.mailboxId;
	}

	$effect(() => {
		const owner = account;
		if (phase !== 'ready' || !owner) return;
		const poll = async () => {
			if (pollingPins || savingPin || document.visibilityState === 'hidden') return;
			pollingPins = true;
			try {
				await flushChanges(db,pinToken(owner),owner.mailboxId).catch(() => showError(new Error(t.changePending)));
				await refreshPins(owner);
			} catch (error) {
				if (account?.id === owner.id) {
					pinOwner = undefined;
					showError(error);
				}
			} finally {
				pollingPins = false;
			}
		};
		const run = () => { void poll(); };
		queueMicrotask(run);
		const timer = setInterval(run, MESSAGE_POLL_MS);
		document.addEventListener('visibilitychange', run);
		return () => {
			pinRevision++;
			clearInterval(timer);
			document.removeEventListener('visibilitychange', run);
		};
	});

	async function togglePin() {
		const owner = account;
		const message = selectedMessage;
		if (!owner || !message || savingPin || pinOwner !== owner.mailboxId || message.accountId !== owner.mailboxId) return;
		const target = !pinnedKeys.has(pinKey(message));
		savingPin = true;
		pinOwner = undefined;
		pinRevision++;
		try {
			await queueChange(db, pinToken(owner), message, target);
		} catch (error) {
			showError(error);
		} finally {
			try {
				if (account?.id === owner.id) await refreshPins(owner);
			} catch (error) {
				showError(error);
			} finally {
				savingPin = false;
			}
		}
	}

	async function changeCategory(message: StoredMessage, name: string, applied: boolean) {
		const owner = account;
		if (!owner || owner.mailboxId !== message.accountId) throw new Error(t.pinAccountChanged);
		await queueChange(db,pinToken(owner),message,applied,name);
		if (owner.id !== account?.id) return;
		await refreshMessages([message.folderId]);
		if (searchResults) {
			searchResults = searchResults.map(row => {
				if (row.accountId !== message.accountId || (row.id !== message.id && (!message.conversationId || row.conversationId !== message.conversationId))) return row;
				const others = (row.categories ?? []).filter(category => category !== name);
				return {...row,categories: applied ? [...others,name] : others};
			});
		}
	}

	async function refreshFolders() {
		const accountId = account?.mailboxId;
		if (!accountId) return;
		await syncFolders(db, token, accountId);
	}

	async function refreshMessages(folderIds: (string | undefined)[]) {
		const accountId = account?.mailboxId;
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

	/** Records a read state in the local copy and in the search on screen. */
	async function storeRead(messageId: string, isRead: boolean) {
		await db.messages.update(messageId, { isRead });
		if (opened?.id === messageId) opened = { ...opened, isRead };
		pins = pins.map(pin => pin.id === messageId ? { ...pin, isRead } : pin);
		searchResults = searchResults?.map((found) => (found.id === messageId ? { ...found, isRead } : found));
	}

	/** Moves the unread count of a folder by one, never below zero. */
	async function shiftUnread(folderId: string, by: 1 | -1) {
		const folder = folders.find((candidate) => candidate.id === folderId);
		if (folder) await db.folders.update(folder.id, { unread: Math.max(0, folder.unread + by) });
	}

	async function openMessage(messageId: string) {
		const message = listed.find((candidate) => candidate.id === messageId);
		opened = message;
		selectedMessageId = messageId;
		if (!message || message.isRead) return;
		await storeRead(messageId, true);
		try {
			await setRead(token, messageId, true);
			await shiftUnread(message.folderId, -1);
		} catch (error) {
			await storeRead(messageId, false);
			showError(error);
		}
	}

	function open(messageId: string) {
		openMessage(messageId).catch(showError);
	}

	function openFolder(folderId: string) {
		clearSearch();
		selectedFolderId = folderId;
		selectedMessageId = undefined;
	}

	async function markUnread() {
		const message = selectedMessage;
		if (!message) return;
		selectedMessageId = undefined;
		await storeRead(message.id, false);
		try {
			await setRead(token, message.id, false);
			await shiftUnread(message.folderId, 1);
		} catch (error) {
			await storeRead(message.id, true);
			showError(error);
		}
	}

	/**
	 * Archives or deletes the open message. It leaves the list at once and
	 * comes back if Microsoft refuses the move. No other message is opened
	 * in its place: opening one marks it read, which the reader did not ask.
	 */
	async function fileAway(destination: 'archive' | 'deleteditems') {
		const message = selectedMessage;
		if (!message) return;
		const foundBefore = searchResults;
		// A search result may or may not be part of the local copy.
		const stored = await db.messages.get(message.id);
		await db.messages.delete(message.id);
		searchResults = searchResults?.filter((found) => found.id !== message.id);
		selectedMessageId = undefined;
		try {
			await moveMessage(token, message.id, destination);
			pinRevision++;
			pins = pins.filter(pin => pin.id !== message.id);
			notice = destination === 'archive' ? t.archived : t.deleted;
		} catch (error) {
			if (stored) await db.messages.put(stored);
			searchResults = foundBefore;
			selectedMessageId = message.id;
			showError(error);
		}
	}

	async function suggestSenders(prefix: string) {
		const mailbox = account?.mailboxId;
		if (!mailbox) return [];
		const addresses = new SvelteSet<string>();
		await db.messages.where('accountId').equals(mailbox).each(message => {
			const address = message.fromAddress.trim().toLowerCase();
			if (address.startsWith(prefix)) addresses.add(address);
		});
		return mailbox === account?.mailboxId ? [...addresses].sort().slice(0,6) : [];
	}

	async function runSearch(query: string, exact = false) {
		const accountId = account?.mailboxId;
		if (!accountId) return;
		const run = ++searchRun;
		searchQuery = query;
		searchResults = undefined;
		selectedMessageId = undefined;
		searching = true;
		try {
			const found = await (exact ? messagesFromSender : searchMessages)(token, query);
			if (run !== searchRun) return;
			searchResults = found.map((item) => mergeMessage(undefined, item, accountId, item.parentFolderId ?? ''));
		} finally {
			if (run === searchRun) searching = false;
		}
	}

	function clearSearch() {
		if (!inSearch) return;
		searchRun++;
		searchQuery = '';
		searchResults = undefined;
		searching = false;
		selectedMessageId = undefined;
	}

	function compose(title: string, start: ComposeStart, answer?: Composing['answer']) {
		composing = { key: ++composeCount, title, start, answer };
	}

	const answerTitles: Record<AnswerKind, string> = {
		reply: t.reply,
		replyAll: t.replyAll,
		forward: t.forward
	};

	function answer(kind: AnswerKind, original: GraphMessageDetail) {
		if (!account) return;
		compose(answerTitles[kind], composeStart(kind, original, [account.username]), { id: original.id, kind });
	}

	async function send(mail: OutgoingMail) {
		const current = composing;
		const answered = current?.answer;
		const sender = account;
		if (!sender) throw new Error('Not signed in');
		const sendingToken = async () => {
			const access = await graphToken(sender);
			if (account?.id !== sender.id) throw new Error('Sending account changed');
			return access;
		};
		if (answered) await answerMessage(sendingToken, answered.id, answered.kind, mail, answered);
		else await sendMail(sendingToken, mail);
		if (current !== composing) return;
		composing = undefined;
		notice = t.sent;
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
			await signOut();
			await db.delete();
			window.location.reload();
		} catch (error) {
			showError(error);
		}
	}
</script>

{#if errorText}
	<div
		class="fixed inset-x-0 top-0 z-30 flex items-center gap-3 bg-danger px-4 py-2 text-label text-white"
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
{:else if pairing}
	<main class="flex h-full items-center justify-center bg-surface-1 p-4">
		<form class="grid max-w-sm gap-4 rounded-2xl bg-surface p-6 shadow-lg" onsubmit={authorizeDevice}>
			<h1 class="text-title font-semibold">{t.deviceTitle}</h1>
			<p class="break-words">{pairing.platform} · {account.username}</p>
			<p>{t.deviceInfo}</p>
			<label>{t.deviceCode}
				<input class="mt-2 w-full rounded-lg bg-surface-1 p-3" required pattern="[a-fA-F0-9]{6}" maxlength="6" autocomplete="off" bind:value={proof} />
			</label>
			<button class="rounded-full bg-primary p-3 text-white" disabled={approving}>{t.deviceApprove}</button>
			<button class="p-2" type="button" disabled={approving} onclick={dismissPairing}>{t.deviceCancel}</button>
		</form>
	</main>
{:else}
	<div class="flex h-full flex-col bg-surface-1">
		<TopBar
			accountName={account.username}
			query={searchQuery}
			suggest={suggestSenders}
			onerror={showError}
			onsearch={(query: string, exact?: boolean) => {
				runSearch(query, exact).catch(showError);
			}}
			onclear={clearSearch}
		/>
		<div class="flex min-h-0 flex-1">
			<div class="hidden w-[220px] shrink-0 lg:block">
				<FolderPane
					{folders}
					selectedId={inSearch ? undefined : selectedFolderId}
					accountName={account.username}
					onselect={openFolder}
					oncompose={() => compose(t.newMessage, { to: '', cc: '', subject: '' })}
					onsignout={leave}
				/>
			</div>
			<div class="flex min-w-0 flex-1 overflow-hidden bg-surface lg:rounded-tl-lg">
				<div
					class={[
						'w-full shrink-0 border-r border-rule md:w-[380px]',
						selectedMessage ? 'hidden md:block' : 'block'
					]}
				>
					<ThreadList
						messages={listed}
						{pinnedKeys}
						selectedId={selectedMessageId}
						title={listTitle}
						unread={inSearch ? 0 : (selectedFolder?.unread ?? 0)}
						busyText={listBusy}
						emptyText={inSearch ? t.noResults : t.emptyFolder}
						onselect={open}
					/>
				</div>
				<div class={['min-w-0 flex-1', selectedMessage ? 'block' : 'hidden md:block']}>
					<ReadingPane
						message={selectedMessage}
						pinned={selectedMessage ? pinnedKeys.has(pinKey(selectedMessage)) : false}
						oncategories={changeCategory}
						onpin={savingPin || pinOwner !== account.mailboxId ? undefined : togglePin}
						token={pinToken(account)}
						ownAddresses={[account.username]}
						onback={() => (selectedMessageId = undefined)}
						onerror={showError}
						onanswer={answer}
						onarchive={() => {
							fileAway('archive').catch(showError);
						}}
						ondelete={() => {
							fileAway('deleteditems').catch(showError);
						}}
						onunread={() => {
							markUnread().catch(showError);
						}}
						onprevious={selectedIndex > 0 ? () => open(listed[selectedIndex - 1]?.id ?? '') : undefined}
						onnext={selectedIndex >= 0 && selectedIndex < listed.length - 1
							? () => open(listed[selectedIndex + 1]?.id ?? '')
							: undefined}
					/>
				</div>
			</div>
		</div>
	</div>

	{#if !composing && !selectedMessage}
		<button
			type="button"
			class="fixed right-4 bottom-4 z-10 flex h-11 items-center gap-2 rounded-full bg-primary px-4 text-body font-medium text-white shadow-lg lg:hidden"
			onclick={() => compose(t.newMessage, { to: '', cc: '', subject: '' })}
		>
			<SquarePen class="size-4" aria-hidden="true" />
			{t.newMessage}
		</button>
	{/if}

	{#if composing}
		{#key composing.key}
			<Compose
				title={composing.title}
				start={composing.start}
				onsend={send}
				onclose={() => (composing = undefined)}
			/>
		{/key}
	{/if}

	{#if notice}
		<p
			class="fixed bottom-4 left-1/2 z-30 -translate-x-1/2 rounded-md bg-ink px-4 py-2 text-label text-surface shadow-lg"
			role="status"
		>
			{notice}
		</p>
	{/if}
{/if}
