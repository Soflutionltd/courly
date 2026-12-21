<script lang="ts">
	import {
		Archive,
		ArrowLeft,
		ChevronDown,
		ChevronUp,
		Forward,
		ImageOff,
		Mail,
		Pin,
		PinOff,
		Reply,
		ReplyAll,
		Trash2,
		TriangleAlert
	} from '@lucide/svelte';
	import type { Component } from 'svelte';
	import ConversationCards from './conversation-cards.svelte';
	import { categoryColors } from '#lib/conversation-state.ts';
	import { fullDate, initials } from '#lib/format.ts';
	import {
		authenticationResults,
		messageDetail,
		type AnswerKind,
		type GraphMessageDetail,
		type GraphRecipient,
		type TokenSource
	} from '#lib/graph.ts';
	import { t } from '#lib/i18n.ts';
	import { hasRemoteImages, mailDocument } from '#lib/mail-html.ts';
	import { ownDomains, senderWarning, withoutTrackingPixels, type SenderWarning } from '#lib/mail-safety.ts';
	import type { StoredMessage } from '#lib/store.ts';

	let {
		message,
		token,
		ownAddresses,
		onback,
		onerror,
		onanswer,
		pinned,
		onpin,
		oncategories,
		onarchive,
		ondelete,
		onunread,
		onprevious,
		onnext
	}: {
		message: StoredMessage | undefined;
		token: TokenSource;
		/** The reader's own addresses: a sender on a near copy of their domain is reported. */
		ownAddresses: string[];
		onback: () => void;
		onerror: (error: unknown) => void;
		onanswer: (kind: AnswerKind, original: GraphMessageDetail) => void;
		pinned: boolean;
		oncategories: (message: StoredMessage, name: string, applied: boolean) => Promise<void>;
		onpin: (() => void) | undefined;
		onarchive: () => void;
		ondelete: () => void;
		onunread: () => void;
		/** Opens the message above in the list; undefined on the first one. */
		onprevious: (() => void) | undefined;
		/** Opens the message below in the list; undefined on the last one. */
		onnext: (() => void) | undefined;
	} = $props();

	let detail = $state<GraphMessageDetail | undefined>();
	let allowImages = $state(false);
	let colors = $state<Awaited<ReturnType<typeof categoryColors>>>(new Map());
	const categories = $derived(message?.categories ?? detail?.categories ?? []);
	$effect(() => {
		const id = messageId;
		colors = new Map();
		if (!id) return;
		let current = true;
		categoryColors(token).then(palette => {
			if (current) colors = palette;
		}, (error: unknown) => {
			if (current) onerror(new Error(t.categoryError, {cause:error}));
		});
		return () => { current = false; };
	});

	let updating = $state(false);
	async function toggleCategory(name: string) {
		if (!message || updating) return;
		updating = true;
		try {
			await oncategories(message, name, !categories.includes(name));
		} catch (error) {
			onerror(new Error(t.categoryError, {cause:error}));
		} finally {
			updating = false;
		}
	}

	const messageId = $derived(message?.id);
	$effect(() => {
		const id = messageId;
		detail = undefined;
		allowImages = false;
		if (!id) return;
		let current = true;
		messageDetail(token, id).then(
			(loaded) => {
				if (current) detail = loaded;
			},
			(error: unknown) => {
				if (current) onerror(error);
			}
		);
		return () => {
			current = false;
		};
	});

	let historyFor = $state<string | null>(null);
	const body = $derived((historyFor === message?.id ? detail?.uniqueBody : undefined) ?? detail?.body ?? { contentType: 'text' as const, content: '' });
	// A tracking pixel is never shown, so it does not count as a blocked image.
	const blocked = $derived(
		!allowImages && body.contentType === 'html' && hasRemoteImages(withoutTrackingPixels(body.content).html)
	);
	const srcdoc = $derived(mailDocument(body, allowImages, t.linkOpens));

	const isOwn = $derived(
		ownAddresses.some((address) => address.toLowerCase() === message?.fromAddress.toLowerCase())
	);
	const warning = $derived(
		detail && message && !isOwn
			? senderWarning(
					{
						name: message.fromName,
						address: message.fromAddress,
						authResults: authenticationResults(detail)
					},
					ownDomains(ownAddresses)
				)
			: undefined
	);

	function warningText(found: SenderWarning): string {
		if (found.kind === 'lookalike') return t.warningLookalike(found.domain, found.resembles);
		if (found.kind === 'nameShowsOtherAddress') return t.warningNameAddress(found.shown, found.actual);
		return t.warningUnverified(found.domain);
	}

	function people(recipients: GraphRecipient[] | undefined): string {
		return (recipients ?? [])
			.map((recipient) => recipient.emailAddress?.name || recipient.emailAddress?.address || '')
			.filter(Boolean)
			.join(', ');
	}

	function answer(kind: AnswerKind) {
		if (detail) onanswer(kind, detail);
	}
</script>

{#snippet tool(Icon: Component, label: string, action: (() => void) | undefined)}
	<button
		type="button"
		class="flex size-8 shrink-0 items-center justify-center rounded text-ink-2 hover:bg-surface-1 disabled:opacity-40 disabled:hover:bg-transparent"
		aria-label={label}
		title={label}
		disabled={!action}
		onclick={action}
	>
		<Icon class="size-4" aria-hidden="true" />
	</button>
{/snippet}

<section class="flex h-full flex-col bg-surface">
	{#if !message}
		<p class="m-auto text-secondary text-ink-3">{t.noSelection}</p>
	{:else}
		<div
			class="flex h-11 shrink-0 items-center overflow-x-auto gap-1 border-b border-rule px-2 md:px-4"
			role="toolbar"
			aria-label={t.messageActions}
		>
			<button
				type="button"
				class="mr-1 flex h-8 shrink-0 items-center gap-1 rounded px-2 text-secondary text-primary hover:bg-surface-1 md:hidden"
				onclick={onback}
			>
				<ArrowLeft class="size-4" aria-hidden="true" />
				{t.back}
			</button>
			{@render tool(Reply, t.reply, detail ? () => answer('reply') : undefined)}
			{@render tool(ReplyAll, t.replyAll, detail ? () => answer('replyAll') : undefined)}
			{@render tool(Forward, t.forward, detail ? () => answer('forward') : undefined)}
			<span class="mx-1 h-5 w-px shrink-0 bg-rule" aria-hidden="true"></span>
			{@render tool(pinned ? PinOff : Pin, pinned ? t.unpin : t.pin, onpin)}
			{@render tool(Archive, t.archive, onarchive)}
			{@render tool(Trash2, t.delete, ondelete)}
			{@render tool(Mail, t.markUnread, onunread)}
			<span class="flex-1"></span>
			{@render tool(ChevronUp, t.previousMessage, onprevious)}
			{@render tool(ChevronDown, t.nextMessage, onnext)}
		</div>
		<header class="shrink-0 border-b border-rule px-6 py-4">
			<h1 class="text-heading font-semibold">{message.subject || t.noSubject}</h1>
			{#if colors.size}
				<details class="mt-1 text-label">
					<summary class="cursor-pointer text-ink-2">{t.categories}</summary>
					<div class="flex max-h-32 flex-wrap gap-2 overflow-auto py-2">
						{#each [...colors.keys()] as name (name)}
							<button type="button" class="rounded-full border border-rule px-2 py-1" aria-pressed={categories.includes(name)} disabled={updating} onclick={() => toggleCategory(name)}>
								{categories.includes(name) ? '✓ ' : ''}{name}
							</button>
						{/each}
					</div>
				</details>
			{/if}
			{#if categories.length}
				<ul aria-label={t.categories} class="mt-2 flex flex-wrap gap-1">
					{#each categories as category (category)}
						<li class="rounded-full bg-surface-2 px-2 py-0.5 text-label" style:background-color={colors.get(category)?.background} style:color={colors.get(category)?.foreground}>{category}</li>
					{/each}
				</ul>
			{/if}
			<div class="mt-3 flex items-start gap-3">
				<span
					class="flex size-9 shrink-0 items-center justify-center rounded-full bg-surface-2 text-label font-semibold text-ink-2"
					aria-hidden="true"
				>
					{initials(message.fromName)}
				</span>
				<div class="min-w-0 flex-1">
					<div class="flex flex-wrap items-baseline gap-x-2">
						<span class="font-semibold">{message.fromName || message.fromAddress}</span>
						{#if message.fromName && message.fromAddress}
							<span class="text-secondary text-ink-3">{message.fromAddress}</span>
						{/if}
						<span class="ml-auto text-label text-ink-3">{fullDate(message.receivedAt)}</span>
					</div>
					{#if detail}
						{#if people(detail.toRecipients)}
							<p class="mt-0.5 truncate text-label text-ink-2">{t.to} : {people(detail.toRecipients)}</p>
						{/if}
						{#if people(detail.ccRecipients)}
							<p class="truncate text-label text-ink-2">{t.cc} : {people(detail.ccRecipients)}</p>
						{/if}
					{/if}
				</div>
			</div>
		</header>
		{#if warning}
			<div class="flex shrink-0 items-center gap-2 bg-warning-surface px-6 py-2 text-label text-warning" role="alert">
				<TriangleAlert class="size-4 shrink-0" aria-hidden="true" />
				<span class="flex-1">{warningText(warning)}</span>
			</div>
		{/if}
		{#if blocked}
			<div class="flex shrink-0 items-center gap-2 bg-surface-1 px-6 py-2 text-label text-ink-2">
				<ImageOff class="size-4" aria-hidden="true" />
				<span class="flex-1">{t.remoteImagesBlocked}</span>
				<button
					type="button"
					class="rounded bg-surface-2 px-2 py-1 text-label text-ink"
					onclick={() => (allowImages = true)}
				>
					{t.showImages}
				</button>
			</div>
		{/if}
		{#if detail}
			<div class="min-h-0 flex-1 overflow-y-auto">
			<iframe
				title={message.subject || t.noSubject}
				class="block h-full min-h-64 w-full bg-white"
				sandbox="allow-popups allow-popups-to-escape-sandbox"
				{srcdoc}
			></iframe>
			{#if message.conversationId}
				{#key JSON.stringify([message.accountId, message.id])}
					<ConversationCards onhistory={(id: string | null) => { historyFor = id; }} {token} conversation={message.conversationId} current={message.id} {onerror} />
				{/key}
			{/if}
			</div>
		{:else}
			<p class="px-6 py-8 text-secondary text-ink-3">{t.loadingMessage}</p>
		{/if}
	{/if}
</section>
