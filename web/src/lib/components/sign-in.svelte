<script lang="ts">
	import logo from '#lib/assets/favicon.svg';
	import { t } from '#lib/i18n.ts';

	let { onsignin, busy }: { onsignin: () => void; busy: boolean } = $props();
</script>

<main class="flex min-h-full items-center justify-center bg-surface-1 px-4">
	<div class="w-full max-w-sm rounded-lg bg-surface p-8 text-center shadow-sm">
		<img src={logo} alt="" class="mx-auto size-14" />
		<h1 class="mt-6 text-heading font-semibold">{t.signInTitle}</h1>
		<p class="mt-2 text-secondary text-ink-2">{t.signInBody}</p>
		<button
			type="button"
			class="mt-6 h-9 w-full rounded bg-primary text-body font-medium text-white disabled:opacity-60"
			disabled={busy}
			onclick={onsignin}
		>
			{t.signInMicrosoft}
		</button>
	</div>
</main>
