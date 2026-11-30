<script lang="ts">
	import { Send, X } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { t } from '#lib/i18n.ts';
	import type { OutgoingMail } from '#lib/graph.ts';
	import { parseRecipients, type ComposeStart } from '#lib/recipients.ts';

	let {
		title,
		start,
		onsend,
		onclose
	}: {
		title: string;
		/** What the fields open with: empty for a new message. */
		start: ComposeStart;
		/** Sends the message; the window closes when the promise resolves. */
		onsend: (mail: OutgoingMail) => Promise<void>;
		onclose: () => void;
	} = $props();

	// The window is created anew for each message: the fields take their
	// starting values once and are the writer's from then on.
	const opened = untrack(() => start);
	let to = $state(opened.to);
	let cc = $state(opened.cc);
	let subject = $state(opened.subject);
	let text = $state('');
	let sending = $state(false);
	let problem = $state<string | undefined>();

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		const parsedTo = parseRecipients(to);
		const parsedCc = parseRecipients(cc);
		const invalid = [...parsedTo.invalid, ...parsedCc.invalid][0];
		if (invalid !== undefined) {
			problem = t.recipientInvalid(invalid);
			return;
		}
		if (parsedTo.recipients.length === 0) {
			problem = t.recipientMissing;
			return;
		}
		problem = undefined;
		sending = true;
		try {
			await onsend({ to: parsedTo.recipients, cc: parsedCc.recipients, subject: subject.trim(), text });
		} catch (error) {
			problem = error instanceof Error ? error.message : String(error);
		} finally {
			sending = false;
		}
	}
</script>

<form
	class="fixed inset-0 z-20 flex flex-col bg-surface shadow-2xl md:inset-auto md:right-6 md:bottom-0 md:h-[520px] md:w-[560px] md:rounded-t-lg md:border md:border-rule"
	aria-label={title}
	onsubmit={submit}
>
	<header class="flex h-10 shrink-0 items-center gap-2 bg-surface-2 px-4 md:rounded-t-lg">
		<h2 class="min-w-0 flex-1 truncate text-body font-semibold">{title}</h2>
		<button
			type="button"
			class="flex size-7 items-center justify-center rounded text-ink-2 hover:bg-surface-1"
			aria-label={t.discard}
			title={t.discard}
			disabled={sending}
			onclick={onclose}
		>
			<X class="size-4" aria-hidden="true" />
		</button>
	</header>
	<label class="flex h-10 shrink-0 items-center gap-3 border-b border-rule px-4">
		<span class="w-10 shrink-0 text-label text-ink-3">{t.to}</span>
		<input
			class="min-w-0 flex-1 bg-transparent text-body outline-none placeholder:text-ink-3"
			placeholder={t.recipientsHint}
			autocomplete="off"
			bind:value={to}
		/>
	</label>
	<label class="flex h-10 shrink-0 items-center gap-3 border-b border-rule px-4">
		<span class="w-10 shrink-0 text-label text-ink-3">{t.cc}</span>
		<input class="min-w-0 flex-1 bg-transparent text-body outline-none" autocomplete="off" bind:value={cc} />
	</label>
	<label class="flex h-10 shrink-0 items-center gap-3 border-b border-rule px-4">
		<span class="w-10 shrink-0 text-label text-ink-3">{t.subject}</span>
		<input class="min-w-0 flex-1 bg-transparent text-body outline-none" bind:value={subject} />
	</label>
	<textarea
		class="min-h-0 flex-1 resize-none bg-transparent px-4 py-3 text-body outline-none"
		aria-label={t.message}
		bind:value={text}
	></textarea>
	{#if problem}
		<p class="shrink-0 px-4 pb-2 text-label text-danger" role="alert">{problem}</p>
	{/if}
	<footer class="flex h-14 shrink-0 items-center gap-2 border-t border-rule px-4">
		<button
			type="submit"
			class="flex h-8 items-center gap-2 rounded bg-primary px-4 text-body font-medium text-white hover:opacity-90 disabled:opacity-60"
			disabled={sending}
		>
			<Send class="size-4" aria-hidden="true" />
			{sending ? t.sending : t.send}
		</button>
		<button
			type="button"
			class="h-8 rounded px-3 text-body text-ink-2 hover:bg-surface-1"
			disabled={sending}
			onclick={onclose}
		>
			{t.discard}
		</button>
	</footer>
</form>
