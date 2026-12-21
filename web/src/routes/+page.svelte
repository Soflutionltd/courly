<script lang="ts">
	import { Globe } from '@lucide/svelte';
	import { onDestroy } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import { signIn, signOut, startAuth, type MailAccount } from '#lib/auth.ts';
	import SignIn from '#lib/components/sign-in.svelte';
	import MailView from '#lib/components/mail-view.svelte';
	import ThreadList from '#lib/components/thread-list.svelte';
	import { t } from '#lib/i18n.ts';
	import { pinKey } from '#lib/pins.ts';
	import { listMailboxes, readInbox, type InboxSnapshot } from '#lib/mailboxes.ts';
	import { openMailDatabase, type MailDatabase, type StoredMessage } from '#lib/store.ts';

	let phase = $state<'starting' | 'signed-out' | 'signing-in' | 'ready'>('starting');
	let accounts = $state<MailAccount[]>([]);
	const account = $derived(accounts[0]);
	let activeId = $state<string>();
	const active = $derived(accounts.find(row => row.id === activeId));
	let initial = $state<StoredMessage>();
	let errorText = $state<string>();
	let notice = $state<string>();
	let pending = $state(false);
	let writing = $state(false);
	let revision = 0;
	const databases = new SvelteMap<string,MailDatabase>();
	const snapshots = new SvelteMap<string,InboxSnapshot>();
	const labels = $derived(new SvelteMap(accounts.map(row => [row.mailboxId,row.username])));
	const keys = $derived(new Set([...snapshots.values()].flatMap(snapshot => snapshot.pins.map(pinKey))));
	const combined = $derived([...snapshots.values()].flatMap(snapshot => snapshot.messages).sort((left,right) =>
		Number(keys.has(pinKey(right))) - Number(keys.has(pinKey(left))) || right.receivedAt - left.receivedAt));
	const rows = $derived(combined.map(row => ({...row,id: JSON.stringify([row.accountId,row.id])})));
	function selectMailbox(id?: string, message?: StoredMessage) {
		if (writing || (activeId === id && !message)) return;
		initial = message;
		revision += 1;
		if (activeId) snapshots.delete(activeId);
		activeId = id;
		if (!id && timer) {
			clearTimeout(timer);
			void poll(direct);
		}
	}
	function openCombined(key:string) {
		const message = combined.find(row => JSON.stringify([row.accountId,row.id]) === key);
		const owner = accounts.find(row => row.mailboxId === message?.accountId);
		if (message && owner) selectMailbox(owner.id,message);
	}
	function showError(error:unknown) {
		errorText = error instanceof Error ? error.message : t.directoryError;
	}
	let stopped = false;
	let direct: MailAccount[] = [];
	let timer: ReturnType<typeof setTimeout> | undefined;
	onDestroy(() => {
		stopped = true;
		clearTimeout(timer);
		for(const db of databases.values()) db.close();
	});
	async function poll(primary: MailAccount[], round = 0) {
		if (stopped) return;
		const current = revision;
		timer = undefined;
		pending = true;
		try {
			const directory = await listMailboxes(primary);
			if (stopped || current !== revision) return;
			for (const item of directory) {
				if (!databases.has(item.id)) databases.set(item.id,openMailDatabase(item.vaultId ? 'courly-' + item.vaultId : 'courly'));
			}
			for (const [id, db] of databases) {
				if (directory.some(row => row.id === id)) continue;
				if (writing && id === activeId) throw new Error(t.directoryError);
				snapshots.delete(id);
				databases.delete(id);
				await db.delete();
			}
			if (JSON.stringify(directory) !== JSON.stringify(accounts)) accounts = directory;
			const outcomes = await Promise.allSettled(directory.map(async item => {
				const db = databases.get(item.id);
				if (!db || item.id === activeId) return;
				const snapshot = await readInbox(item,db,round % 3 === 0 || !snapshots.has(item.id));
				if (!stopped && current === revision) snapshots.set(item.id,snapshot);
			}));
			if (outcomes.some(item => item.status === 'rejected')) throw new Error(t.directoryError);
			if (errorText === t.directoryError) errorText = undefined;
		} catch { errorText = t.directoryError; }
		finally {
			pending = false;
			if (!stopped) timer = setTimeout(() => { void poll(primary,round+1); },current === revision ? 20000 : 0);
		}
	}
	$effect(() => {
		if (!notice) return;
		const hide = setTimeout(() => (notice = undefined), 4000);
		return () => clearTimeout(hide);
	});
	let pairing = $state<{ mailboxes: boolean; platform: string; prefix: string; checksum: string; expires: number }>();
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
				body: JSON.stringify({ mailboxes: pairing.mailboxes, checksum: pairing.checksum, device: pairing.prefix + proof.toLowerCase(), platform: pairing.platform, identity: account.username })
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
		if (fragment.startsWith('#pair/') || fragment.startsWith('#mailboxes/')) {
			history.replaceState(history.state, '', location.pathname + location.search);
			sessionStorage.setItem(pairingKey, fragment + '/' + String(Date.now() + 300000));
		}
		const match = /^#(?:pair|mailboxes)\/(Mac|iPhone|iPad|Android|Windows|Linux)\/([0-9a-f]{58})([0-9a-f]{16})\/(\d{13})$/.exec(sessionStorage.getItem(pairingKey) ?? '');
		if (match && Number(match[4]) > Date.now()) pairing = { mailboxes: sessionStorage.getItem(pairingKey)?.startsWith('#mailboxes/') === true, platform:match[1], prefix:match[2], checksum:match[3], expires:Number(match[4]) };
		else sessionStorage.removeItem(pairingKey);
		startAuth().then(
			(signedIn) => {
				direct = signedIn;
				accounts = signedIn;
				phase = signedIn.length ? 'ready' : 'signed-out';
				if (signedIn[0]) {
					activeId = signedIn[0].id;
					databases.set(activeId,openMailDatabase());
					void poll(signedIn);
				}
			},
			(error: unknown) => {
				phase = 'signed-out';
				showError(error);
			}
		);
	});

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
			stopped = true;
			clearTimeout(timer);
			await Promise.all([...databases.values()].map(db => db.delete()));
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
			<p>{pairing.mailboxes ? t.mailboxInfo : t.deviceInfo}</p>
			<label>{t.deviceCode}
				<input class="mt-2 w-full rounded-lg bg-surface-1 p-3" required pattern="[a-fA-F0-9]{6}" maxlength="6" autocomplete="off" bind:value={proof} />
			</label>
			<button class="rounded-full bg-primary p-3 text-white" disabled={approving}>{t.deviceApprove}</button>
			<button class="p-2" type="button" disabled={approving} onclick={dismissPairing}>{t.deviceCancel}</button>
		</form>
	</main>
{:else}
	<div class="flex h-full flex-col lg:flex-row">
		<nav inert={writing} aria-label={t.allAccounts} class="flex shrink-0 gap-2 overflow-auto border-rule bg-surface-1 p-2 lg:w-14 lg:flex-col lg:border-r">
			<button class="grid size-10 shrink-0 place-items-center rounded-full bg-surface text-primary aria-pressed:ring-2" aria-label={t.allAccounts} title={t.allAccounts} aria-pressed={!active} onclick={() => selectMailbox()}>
				<Globe class="size-5" />
			</button>
			{#each accounts as item (item.id)}
				<button class="grid size-10 shrink-0 place-items-center rounded-full bg-selected text-label font-semibold text-primary aria-pressed:ring-2" aria-pressed={activeId === item.id} title={item.username} aria-label={item.username} onclick={() => selectMailbox(item.id)}>
					{item.username.slice(0,1).toUpperCase()}{item.username.split('@')[1]?.slice(0,1).toUpperCase() ?? ''}
				</button>
			{/each}
		</nav>
		<div class="min-h-0 min-w-0 flex-1">
			{#if active && databases.has(active.id)}
				{#key active.id}
					<MailView onwriting={(value: boolean) => { writing = value; }} account={active} db={databases.get(active.id)!} {initial} {leave} />
				{/key}
			{:else}
				<ThreadList messages={rows} pinnedKeys={keys} selectedId={undefined} title={t.allAccounts}
					unread={rows.filter(row => !row.isRead).length} busyText={pending ? t.syncing : undefined}
					emptyText={t.emptyFolder} onselect={openCombined} {labels} />
			{/if}
		</div>
	</div>

	{#if notice}
		<p
			class="fixed bottom-4 left-1/2 z-30 -translate-x-1/2 rounded-md bg-ink px-4 py-2 text-label text-surface shadow-lg"
			role="status"
		>
			{notice}
		</p>
	{/if}
{/if}
