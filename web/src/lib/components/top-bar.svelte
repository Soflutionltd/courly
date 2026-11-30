<script lang="ts">
	import { Search, X } from '@lucide/svelte';
	import logo from '#lib/assets/favicon.svg';
	import { initials } from '#lib/format.ts';
	import { t } from '#lib/i18n.ts';

	let {
		accountName,
		query,
		onsearch,
		onclear
	}: {
		accountName: string;
		/** The search on screen, empty when the list shows a folder. */
		query: string;
		onsearch: (query: string) => void;
		onclear: () => void;
	} = $props();

	// The field follows the search shown (cleared from elsewhere, it empties)
	// and is the reader's to type in between.
	let typed = $derived(query);

	function submit(event: SubmitEvent) {
		event.preventDefault();
		const wanted = typed.trim();
		if (wanted) onsearch(wanted);
		else onclear();
	}

	function clear() {
		typed = '';
		onclear();
	}
</script>

<header class="flex h-14 shrink-0 items-center gap-3 bg-surface-1 px-3 md:gap-4 md:px-4">
	<div class="flex shrink-0 items-center gap-2 lg:w-[204px]">
		<img src={logo} alt="" class="size-7" />
		<span class="hidden text-title font-semibold sm:inline">{t.appName}</span>
	</div>
	<form class="flex h-9 min-w-0 flex-1 items-center gap-2 rounded-full bg-surface px-3" role="search" onsubmit={submit}>
		<Search class="size-4 shrink-0 text-ink-3" aria-hidden="true" />
		<input
			type="search"
			class="min-w-0 flex-1 bg-transparent text-body outline-none placeholder:text-ink-3"
			placeholder={t.search}
			aria-label={t.search}
			bind:value={typed}
		/>
		{#if typed || query}
			<button
				type="button"
				class="flex size-6 shrink-0 items-center justify-center rounded text-ink-2 hover:bg-surface-1"
				aria-label={t.clearSearch}
				title={t.clearSearch}
				onclick={clear}
			>
				<X class="size-4" aria-hidden="true" />
			</button>
		{/if}
	</form>
	<span
		class="flex size-8 shrink-0 items-center justify-center rounded-full bg-selected text-label font-semibold text-primary"
		role="img"
		aria-label={t.account(accountName)}
		title={accountName}
	>
		{initials(accountName.split('@')[0] ?? accountName)}
	</span>
</header>
