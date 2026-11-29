<script lang="ts">
	import { ArrowLeft, ImageOff, TriangleAlert } from '@lucide/svelte';
	import { fullDate } from '#lib/format.ts';
	import {
		authenticationResults,
		messageDetail,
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
		onerror
	}: {
		message: StoredMessage | undefined;
		token: TokenSource;
		/** The reader's own addresses: a sender on a near copy of their domain is reported. */
		ownAddresses: string[];
		onback: () => void;
		onerror: (error: unknown) => void;
	} = $props();

	let detail = $state<GraphMessageDetail | undefined>();
	let allowImages = $state(false);

	$effect(() => {
		const id = message?.id;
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

	const body = $derived(detail?.body ?? { contentType: 'text' as const, content: '' });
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
</script>

<section class="flex h-full flex-col bg-surface">
	{#if !message}
		<p class="m-auto text-secondary text-ink-3">{t.noSelection}</p>
	{:else}
		<header class="shrink-0 border-b border-rule px-6 py-4">
			<button
				type="button"
				class="mb-2 flex items-center gap-1 text-secondary text-primary md:hidden"
				onclick={onback}
			>
				<ArrowLeft class="size-4" aria-hidden="true" />
				{t.back}
			</button>
			<h1 class="text-title font-semibold">{message.subject || t.noSubject}</h1>
			<div class="mt-2 flex flex-wrap items-baseline gap-x-2">
				<span class="font-semibold">{message.fromName || message.fromAddress}</span>
				{#if message.fromName && message.fromAddress}
					<span class="text-secondary text-ink-3">{message.fromAddress}</span>
				{/if}
				<span class="ml-auto text-label text-ink-3">{fullDate(message.receivedAt)}</span>
			</div>
			{#if detail}
				{#if people(detail.toRecipients)}
					<p class="mt-1 text-label text-ink-2">{t.to} : {people(detail.toRecipients)}</p>
				{/if}
				{#if people(detail.ccRecipients)}
					<p class="text-label text-ink-2">{t.cc} : {people(detail.ccRecipients)}</p>
				{/if}
			{/if}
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
			<iframe
				title={message.subject || t.noSubject}
				class="min-h-0 w-full flex-1 bg-white"
				sandbox="allow-popups allow-popups-to-escape-sandbox"
				{srcdoc}
			></iframe>
		{:else}
			<p class="px-6 py-8 text-secondary text-ink-3">{t.loadingMessage}</p>
		{/if}
	{/if}
</section>
