<script lang="ts">
	let { preview }: { preview: string } = $props();
</script>

<code class="command-preview">{preview}</code>

<style>
	.command-preview {
		display: block;
		min-width: 0;
		max-width: 100%;
		overflow-wrap: anywhere;
		white-space: pre-wrap;
		font-family: ui-monospace, monospace;
		color: var(--exec-ink);
	}
</style>
