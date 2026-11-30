<script lang="ts" module>
	import type { ActivityThreadTarget } from '../../types';

	export interface ActivityStreamThreadSelection {
		target: ActivityThreadTarget & { with: string };
		organizationId: string;
		opener: HTMLElement;
		fallback: HTMLElement | null;
	}
</script>

<script lang="ts">
	import ActivityThreadPanel from '../thread/ActivityThreadPanel.svelte';
	import { getActivityFeed } from './activity-feed-controller.svelte';

	let { selection, onClose }: { selection: ActivityStreamThreadSelection; onClose: () => void } =
		$props();
	const feed = getActivityFeed();
	let open = $state(true);

	function restoreFocus(event: Event) {
		const { opener, fallback } = selection;
		const focus = opener.isConnected ? opener : fallback;
		if (focus?.isConnected) {
			event.preventDefault();
			focus.focus();
		}
		onClose();
	}
</script>

<ActivityThreadPanel
	bind:open
	organizationId={selection.organizationId}
	target={selection.target}
	title={selection.target.with}
	accessRevoked={!feed.allowsConversation(selection.target.conversationId)}
	onRefreshAccess={() => feed.onActivityChanged(selection.organizationId)}
	onConversationDenied={(orgId, conversationId) => feed.denyConversation(orgId, conversationId)}
	onCloseAutoFocus={restoreFocus}
/>
