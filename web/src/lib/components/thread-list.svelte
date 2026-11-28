<script lang="ts">
	import { Flag, Paperclip } from '@lucide/svelte';
	import { initials, listDate } from '#lib/format.ts';
	import { t } from '#lib/i18n.ts';
	import type { StoredMessage } from '#lib/store.ts';

	let {
		messages,
		selectedId,
		title,
		syncing,
		onselect
	}: {
		messages: StoredMessage[];
		selectedId: string | undefined;
		title: string;
		syncing: boolean;
		onselect: (messageId: string) => void;
	} = $props();
</script>

<section class="flex h-full flex-col bg-surface" aria-label={title}>
	<header class="flex h-12 shrink-0 items-center justify-between border-b border-rule px-4">
		<h2 class="truncate text-title font-semibold">{title}</h2>
		{#if syncing}
			<span class="text-label text-ink-3">{t.syncing}</span>
		{/if}
	</header>
	{#if messages.length === 0}
		<p class="px-4 py-8 text-center text-secondary text-ink-3">{syncing ? t.syncing : t.emptyFolder}</p>
	{:else}
		<ul class="flex-1 overflow-y-auto">
			{#each messages as message (message.id)}
				<li class="border-b border-rule">
					<button
						type="button"
						class={[
							'flex h-[68px] w-full items-center text-left',
							message.id === selectedId ? 'bg-selected' : 'hover:bg-surface-1'
						]}
						onclick={() => onselect(message.id)}
					>
						<span class="flex w-[22px] shrink-0 justify-center">
							{#if !message.isRead}
								<span class="size-1.5 rounded-full bg-primary" aria-label="Non lu"></span>
							{/if}
						</span>
						<span
							class="flex size-8 shrink-0 items-center justify-center rounded-full bg-surface-2 text-label font-semibold text-ink-2"
							aria-hidden="true"
						>
							{initials(message.fromName)}
						</span>
						<span class="ml-3 flex min-w-0 flex-1 flex-col pr-4">
							<span class="flex items-baseline gap-2">
								<span
									class={[
										'flex-1 truncate',
										message.isRead ? 'text-ink' : 'font-semibold text-primary'
									]}
								>
									{message.fromName || message.fromAddress}
								</span>
								{#if message.hasAttachments}
									<Paperclip class="size-3 shrink-0 text-ink-3" aria-label="Pièce jointe" />
								{/if}
								{#if message.flagged}
									<Flag class="size-3 shrink-0 text-danger" aria-label="Indicateur" />
								{/if}
								<span class="shrink-0 text-caption text-ink-3">{listDate(message.receivedAt)}</span>
							</span>
							<span class={['truncate', message.isRead ? 'text-ink' : 'font-semibold text-primary']}>
								{message.subject || t.noSubject}
							</span>
							<span class="truncate text-secondary text-ink-3">{message.preview}</span>
						</span>
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</section>
