<script lang="ts">
	import {
		Archive,
		File,
		Folder,
		Inbox,
		LogOut,
		Send,
		ShieldAlert,
		SquarePen,
		Trash2
	} from '@lucide/svelte';
	import type { Component } from 'svelte';
	import { folderLabel } from '#lib/format.ts';
	import type { FolderRole } from '#lib/graph.ts';
	import { t } from '#lib/i18n.ts';
	import type { StoredFolder } from '#lib/store.ts';

	let {
		folders,
		selectedId,
		accountName,
		onselect,
		oncompose,
		onsignout
	}: {
		folders: StoredFolder[];
		/** The folder on screen, or undefined while the list shows a search. */
		selectedId: string | undefined;
		accountName: string;
		onselect: (folderId: string) => void;
		oncompose: () => void;
		onsignout: () => void;
	} = $props();

	const icons: Record<FolderRole, Component> = {
		inbox: Inbox,
		drafts: File,
		sentitems: Send,
		archive: Archive,
		junkemail: ShieldAlert,
		deleteditems: Trash2
	};

	const mainFolders = $derived(folders.filter((folder) => folder.role));
	const otherFolders = $derived(folders.filter((folder) => !folder.role));
</script>

{#snippet row(folder: StoredFolder)}
	{@const Icon = folder.role ? icons[folder.role] : Folder}
	{@const selected = folder.id === selectedId}
	<li>
		<button
			type="button"
			class={[
				'flex h-8 w-full items-center gap-3 rounded-md px-3 text-left text-body',
				selected ? 'bg-selected font-semibold text-primary' : 'text-ink hover:bg-surface-2'
			]}
			aria-current={selected ? 'page' : undefined}
			onclick={() => onselect(folder.id)}
		>
			<Icon class={['size-4 shrink-0', selected ? 'text-primary' : 'text-ink-2']} aria-hidden="true" />
			<span class="flex-1 truncate">{folderLabel(folder.role, folder.name)}</span>
			{#if folder.unread > 0 && folder.role !== 'deleteditems' && folder.role !== 'junkemail'}
				<span class="text-label font-semibold text-primary">{folder.unread}</span>
			{/if}
		</button>
	</li>
{/snippet}

<nav class="flex h-full flex-col bg-surface-1" aria-label={t.folders}>
	<div class="px-3 pt-1 pb-3">
		<button
			type="button"
			class="flex h-9 w-full items-center gap-2 rounded-md bg-primary px-3 text-body font-medium text-white hover:opacity-90"
			onclick={oncompose}
		>
			<SquarePen class="size-4" aria-hidden="true" />
			{t.newMessage}
		</button>
	</div>
	<div class="flex-1 overflow-y-auto px-2">
		<ul>
			{#each mainFolders as folder (folder.id)}
				{@render row(folder)}
			{/each}
		</ul>
		{#if otherFolders.length > 0}
			<h2 class="px-3 pt-4 pb-1 text-label text-ink-3">{t.otherFolders}</h2>
			<ul>
				{#each otherFolders as folder (folder.id)}
					{@render row(folder)}
				{/each}
			</ul>
		{/if}
	</div>
	<div class="border-t border-rule px-2 py-2">
		<p class="truncate px-3 pb-1 text-label text-ink-3" title={accountName}>{accountName}</p>
		<button
			type="button"
			class="flex h-8 w-full items-center gap-3 rounded-md px-3 text-left text-secondary text-ink-2 hover:bg-surface-2"
			onclick={onsignout}
		>
			<LogOut class="size-4 shrink-0" aria-hidden="true" />
			<span class="truncate">{t.signOut}</span>
		</button>
	</div>
</nav>
