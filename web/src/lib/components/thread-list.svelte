<script lang="ts">
	import { Flag, Paperclip, Pin } from '@lucide/svelte';
	import { initials, listDate } from '#lib/format.ts';
	import { pinKey } from '#lib/pins.ts';
	import { t } from '#lib/i18n.ts';
	import type { StoredMessage } from '#lib/store.ts';

	let {
		labels,
		messages,
		pinnedKeys,
		selectedId,
		title,
		unread,
		busyText,
		emptyText,
		onselect
	}: {
		labels?: ReadonlyMap<string,string>;
		messages: StoredMessage[];
		pinnedKeys: Set<string>;
		selectedId: string | undefined;
		title: string;
		/** Unread messages of what is listed; the count shows when above zero. */
		unread: number;
		/** What is going on behind the list (syncing, searching), if anything. */
		busyText: string | undefined;
		emptyText: string;
		onselect: (messageId: string) => void;
	} = $props();
</script>

<section class="flex h-full flex-col bg-surface" aria-label={title}>
	<header class="flex h-11 shrink-0 items-center gap-3 border-b border-rule px-4">
		<h2 class="min-w-0 flex-1 truncate text-title font-semibold">{title}</h2>
		<span class="shrink-0 text-label text-ink-3" aria-live="polite">
			{busyText ?? (unread > 0 ? t.unreadCount(unread) : '')}
		</span>
	</header>
	{#if messages.length === 0}
		<p class="px-4 py-10 text-center text-secondary text-ink-3">{busyText ?? emptyText}</p>
	{:else}
		<ul class="flex-1 overflow-y-auto">
			{#each messages as message (message.id)}
				{@const selected = message.id === selectedId}
				<li class="border-b border-rule">
					<button
						type="button"
						class={[
							'flex h-[72px] w-full items-center text-left',
							selected ? 'bg-selected' : 'hover:bg-surface-1'
						]}
						aria-current={selected ? 'true' : undefined}
						onclick={() => onselect(message.id)}
					>
						<span class="flex w-[22px] shrink-0 justify-center">
							{#if !message.isRead}
								<span class="size-1.5 rounded-full bg-primary" role="img" aria-label={t.unread}></span>
							{/if}
						</span>
						<span
							class="flex size-9 shrink-0 items-center justify-center rounded-full bg-surface-2 text-label font-semibold text-ink-2"
							aria-hidden="true"
						>
							{initials(message.fromName)}
						</span>
						<span class="ml-3 flex min-w-0 flex-1 flex-col gap-px pr-4">
							<span class="flex items-baseline gap-2">
								<span
									class={[
										'flex-1 truncate',
										message.isRead ? 'text-ink' : 'font-semibold text-primary'
									]}
								>
									{message.fromName || message.fromAddress}
								</span>
								{#if pinnedKeys.has(pinKey(message))}
									<Pin class="size-3.5 shrink-0 self-center text-primary" aria-label={t.pinned} />
								{/if}
								{#if message.hasAttachments}
									<Paperclip class="size-3 shrink-0 self-center text-ink-3" aria-label={t.hasAttachment} />
								{/if}
								{#if message.flagged}
									<Flag class="size-3 shrink-0 self-center text-danger" aria-label={t.flagged} />
								{/if}
								<span class="shrink-0 text-caption text-ink-3">{listDate(message.receivedAt)}</span>
							</span>
							<span class={['truncate', message.isRead ? 'text-ink' : 'font-semibold text-primary']}>
								{message.subject || t.noSubject}
							</span>
							<span class="truncate text-secondary text-ink-3">{labels ? (labels.get(message.accountId) ?? '') + ' · ' : ''}{message.preview}</span>
						</span>
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</section>
