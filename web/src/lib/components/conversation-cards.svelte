<script lang="ts">
	import { ChevronDown, ChevronRight } from '@lucide/svelte';
	import { onMount } from 'svelte';
	import { cardKey, cardState, otherMessages, type Entries, type Member } from '#lib/conversation-state.ts';
	import { messageDetail, type TokenSource } from '#lib/graph.ts';
	import { t } from '#lib/i18n.ts';
	import { fullDate } from '#lib/format.ts';
	import { mailDocument } from '#lib/mail-html.ts';

	let { token, conversation, current, onhistory, onerror }: {
		token: TokenSource; conversation: string; current: string; onhistory: (id: string | null) => void; onerror: (error: unknown) => void;
	} = $props();

	let members = $state<Member[]>([]);
	let choices = $state<Entries>({});
	let saving = $state(false);
	let revision = 0;
	let active = true;
	let reading = false;

	async function refresh() {
		if (saving || reading || document.hidden) return;
		reading = true;
		const start = revision;
		try {
			const rows = await otherMessages(token, conversation, current);
			if (!active) return;
			members = rows;
			onhistory(rows.length ? current : null);
			if (!rows.length) return;
			const latest = await cardState(token);
			if (active && start === revision) choices = latest;
		} catch (error) {
			if (active) onerror(new Error(t.cardSyncError, {cause:error}));
		} finally {
			reading = false;
		}
	}

	onMount(() => {
		const run = () => { void refresh(); };
		run();
		const timer = setInterval(run, 60_000);
		document.addEventListener('visibilitychange', run);
		return () => {
			active = false;
			clearInterval(timer);
			document.removeEventListener('visibilitychange', run);
		};
	});

	async function toggle(key: string, open: boolean) {
		if (saving) return;
		saving = true;
		revision++;
		try {
			choices = await cardState(token, { key, open });
		} catch (error) {
			if (active) onerror(new Error(t.cardSyncError, {cause:error}));
		} finally {
			saving = false;
		}
	}

	async function renderBody(id: string) {
		const detail = await messageDetail(token, id);
		return mailDocument(detail.uniqueBody ?? detail.body ?? {contentType:'text',content:''}, false, t.linkOpens);
	}
</script>

{#each members as member (member.id)}
	{@const key = cardKey(member)}
	{@const open = choices[key]?.[1] === true}
	<article class="mx-4 mb-3 overflow-hidden rounded-xl border border-rule bg-surface-1">
		<button type="button" class="flex w-full items-center gap-2 px-4 py-3 text-left" aria-expanded={open} disabled={saving} onclick={() => toggle(key, !open)}>
			{#if open}<ChevronDown class="size-4" />{:else}<ChevronRight class="size-4" />{/if}
			<span class="min-w-0 flex-1 truncate">{member.from?.emailAddress?.name || member.from?.emailAddress?.address || member.subject || t.noSubject}</span>
			{#if member.receivedDateTime}<span class="text-label text-ink-3">{fullDate(Date.parse(member.receivedDateTime))}</span>{/if}
		</button>
		{#if open}
			{#await renderBody(member.id)}
				<p class="p-4">{t.loadingMessage}</p>
			{:then srcdoc}
				<iframe class="h-72 w-full bg-white" title={member.subject || t.noSubject} sandbox="allow-popups allow-popups-to-escape-sandbox" {srcdoc}></iframe>
			{:catch}
				<p role="alert" class="p-4">{t.cardReadError}</p>
			{/await}
		{/if}
	</article>
{/each}
