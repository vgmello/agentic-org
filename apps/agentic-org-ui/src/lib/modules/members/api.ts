import type { MemberKind } from '$lib/proto';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { unavailableCall } from '$lib/platform/unavailable-api';
import { orgApi } from '$lib/modules/organization/api';
import { workItemsApi } from '$lib/modules/workitems/api';
import { createHttpMembersApi } from './http-api';
import type {
	ActivityEntry,
	AssignableTask,
	ConversationRow,
	MemberProfile,
	MemberRow,
	RoleView,
	RunNowResult,
	SessionFile,
	SessionTranscriptWire,
	SignInLink,
	Turn,
	WorkRow
} from './types';

/**
 * What the Members directory, the member profile and the session log read and change. Errors are `AppError`s:
 * `busy` and `cannot_start` from runNow, `wrong_password` from handOverOwnership, `not_authorized` anywhere.
 */
export interface MembersApi {
	/** Everyone in the organization, people and agents, former members included. */
	directory(organizationId: string, signal?: AbortSignal): Promise<MemberRow[]>;
	/** `kind`, when the caller knows it, lets an agent's session read start at once instead of after the snapshot. */
	profile(
		organizationId: string,
		memberId: string,
		signal?: AbortSignal,
		kind?: MemberKind
	): Promise<MemberProfile>;
	work(organizationId: string, memberId: string): Promise<WorkRow[]>;
	conversations(organizationId: string, memberId: string): Promise<ConversationRow[]>;
	activity(organizationId: string, memberId: string): Promise<ActivityEntry[]>;
	/** Agents only: newest first. */
	runs(organizationId: string, memberId: string): Promise<Turn[]>;
	/**
	 * The office supplies only the parsed, redacted session log. Sample mode supplies a synthetic file.
	 * `not_found` when no log was kept.
	 */
	sessionFile(
		organizationId: string,
		memberId: string,
		runId: string,
		signal?: AbortSignal,
		cursor?: number
	): Promise<SessionFile | SessionTranscriptWire>;
	role(organizationId: string, memberId: string): Promise<RoleView>;
	/**
	 * Run now, with an optional note. Rejects `busy` while a turn is open (RUN-4) and `cannot_start` with the reason.
	 * Answers the recorded turn (`accepted` until the office confirms the start) and the profile after it.
	 */
	runNow(organizationId: string, memberId: string, note: string): Promise<RunNowResult>;
	setAllowHiring(organizationId: string, memberId: string, on: boolean): Promise<void>;
	/**
	 * Move home team (our-org-in-the-app §8, TEAM-6): one operation that records `toTeamId` as the employee's one home
	 * team. Refuses `conflict` when it is already their home team or they are already in that team.
	 */
	moveHomeTeam(organizationId: string, memberId: string, toTeamId: string): Promise<void>;
	assignableTasks(organizationId: string): Promise<AssignableTask[]>;
	assignTask(organizationId: string, memberId: string, ref: string): Promise<void>;
	/*
	 * Sign-in access (offices-and-teams-ux §7.4): the one contract for it. The member profile and Settings › Members and
	 * access both call these through SignInAccessDialogs. Each refuses `not_authorized` for anyone but the owner or the
	 * administrator, and `not_found` for a person no longer in the organization.
	 */
	/** A one-time registration link, shown once. Inviting again cancels the previous link. Refused for a deactivated person. */
	inviteToSignIn(organizationId: string, memberId: string): Promise<SignInLink>;
	/** A one-time set-new-password link, shown once. Refused for anyone without an account. */
	newSignInLink(organizationId: string, memberId: string): Promise<SignInLink>;
	/** Signs the person out everywhere. Refused `conflict` for the owner ("Hand over ownership first."), and without an account. */
	removeAccess(organizationId: string, memberId: string): Promise<void>;
	/** Moves ownership in one operation, after the owner's password. */
	handOverOwnership(organizationId: string, toMemberId: string, password: string): Promise<void>;
}

function signedInSession() {
	return appSession.state.kind === 'signed-in' ? appSession.state.session : undefined;
}

const gatewayMembersApi = createHttpMembersApi({
	http: {
		read: (path, signal) => appSession.controller().read(path, signal),
		submit: (path, body, signal) => appSession.controller().submit(path, body, signal)
	},
	orgApi,
	workItemsApi,
	session: () => {
		const s = signedInSession();
		return s ? { accountAdmin: s.admin } : undefined;
	}
});

// Apply the same signed-in guard to every operation without repeating each call's wrapper.
function signedInCall<Args extends unknown[], Result>(method: (...args: Args) => Promise<Result>) {
	return (...args: Args): Promise<Result> =>
		signedInSession() ? method(...args) : unavailableCall();
}

// Production members API backed by `/api/v1/organizations/{org}` snapshot, mutations and access routes.
// Under `bun run dev:mock`, e2e/fakes/modules/members.ts stands in for this file.
export const membersApi: MembersApi = Object.freeze<MembersApi>({
	directory: signedInCall(gatewayMembersApi.directory),
	profile: signedInCall(gatewayMembersApi.profile),
	work: signedInCall(gatewayMembersApi.work),
	conversations: signedInCall(gatewayMembersApi.conversations),
	activity: signedInCall(gatewayMembersApi.activity),
	runs: signedInCall(gatewayMembersApi.runs),
	sessionFile: signedInCall(gatewayMembersApi.sessionFile),
	role: signedInCall(gatewayMembersApi.role),
	runNow: signedInCall(gatewayMembersApi.runNow),
	setAllowHiring: signedInCall(gatewayMembersApi.setAllowHiring),
	moveHomeTeam: signedInCall(gatewayMembersApi.moveHomeTeam),
	assignableTasks: signedInCall(gatewayMembersApi.assignableTasks),
	assignTask: signedInCall(gatewayMembersApi.assignTask),
	inviteToSignIn: signedInCall(gatewayMembersApi.inviteToSignIn),
	newSignInLink: signedInCall(gatewayMembersApi.newSignInLink),
	removeAccess: signedInCall(gatewayMembersApi.removeAccess),
	handOverOwnership: signedInCall(gatewayMembersApi.handOverOwnership)
});
