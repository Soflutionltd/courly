<script lang="ts">
	import {
		Archive,
		File,
		Folder,
		Inbox,
		LogOut,
		Send,
		ShieldAlert,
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
		onsignout
	}: {
		folders: StoredFolder[];
		selectedId: string | undefined;
		accountName: string;
		onselect: (folderId: string) => void;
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
</script>

<nav class="flex h-full flex-col bg-surface-1" aria-label="Dossiers">
	<div class="truncate px-4 pt-4 pb-2 text-label font-semibold text-ink-2" title={accountName}>
		{accountName}
	</div>
	<ul class="flex-1 overflow-y-auto px-2">
		{#each folders as folder (folder.id)}
			{@const Icon = folder.role ? icons[folder.role] : Folder}
			<li>
				<button
					type="button"
					class={[
						'flex h-8 w-full items-center gap-2 rounded px-2 text-left text-body',
						folder.id === selectedId ? 'bg-selected font-semibold' : 'hover:bg-surface-2'
					]}
					aria-current={folder.id === selectedId ? 'page' : undefined}
					onclick={() => onselect(folder.id)}
				>
					<Icon class="size-4 shrink-0 text-ink-2" aria-hidden="true" />
					<span class="flex-1 truncate">{folderLabel(folder.role, folder.name)}</span>
					{#if folder.unread > 0 && folder.role !== 'deleteditems' && folder.role !== 'junkemail'}
						<span class="text-caption font-semibold text-primary">{folder.unread}</span>
					{/if}
				</button>
			</li>
		{/each}
	</ul>
	<button
		type="button"
		class="m-2 flex h-8 items-center gap-2 rounded px-2 text-secondary text-ink-2 hover:bg-surface-2"
		onclick={onsignout}
	>
		<LogOut class="size-4" aria-hidden="true" />
		{t.signOut}
	</button>
</nav>
