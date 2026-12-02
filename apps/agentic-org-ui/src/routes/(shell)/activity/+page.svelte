<script lang="ts">
	import { provideAttachmentOrgId } from '$lib/components/attachments/context';
	import ActivityCommandCenter from '$lib/modules/activity/features/command-center/ActivityCommandCenter.svelte';
	import { pageTitle } from '$lib/nav';

	let { data } = $props();
	provideAttachmentOrgId(() => data.connection.organization.id);
</script>

<svelte:head><title>{pageTitle('Activity')}</title></svelte:head>

<ActivityCommandCenter
	organizationId={data.connection.organization.id}
	organizationName={data.connection.organization.name}
	snapshot={data.snapshot}
/>
