import { asBool, asNonEmptyStr, asNum, asRec, asStr, asStrList } from '$lib/platform/http/decode';
import type { LocalDomainView } from '../../types';

export type LocalDomainState = 'not_installed' | 'ready' | 'transitioning' | 'enabled';

export type LocalDomainErrorKind =
	'not_authorized' | 'conflict' | 'invalid_request' | 'unavailable';

export interface DescribedLocalDomainError {
	kind: LocalDomainErrorKind;
	message: string;
}

function asValidPort(value: unknown): number | undefined {
	const num = asNum(value);
	if (num === undefined || !Number.isInteger(num) || num < 1 || num > 65535) return undefined;
	return num;
}

/** Strictly decodes an untrusted wire object into a `LocalDomainView`. */
export function decodeLocalDomainView(raw: unknown): LocalDomainView | undefined {
	const r = asRec(raw);
	if (!r) return undefined;

	const enabled = asBool(r.enabled);
	const os_dns_configured = asBool(r.os_dns_configured);
	const os_socket_activation_installed = asBool(r.os_socket_activation_installed);
	const os_socket_activation_active = asBool(r.os_socket_activation_active);
	const os_ca_trusted = asBool(r.os_ca_trusted);
	const router_running = asBool(r.router_running);
	const route_registered = asBool(r.route_registered);
	if (
		enabled === undefined ||
		os_dns_configured === undefined ||
		os_socket_activation_installed === undefined ||
		os_socket_activation_active === undefined ||
		os_ca_trusted === undefined ||
		router_running === undefined ||
		route_registered === undefined
	) {
		return undefined;
	}

	// Backend LocalDomainController::status may return empty domain/origin/active_origin
	// (with diagnostic issues) when the instance slug is ineligible or active_listen is None.
	const domainRaw = asStr(r.domain);
	const originRaw = asStr(r.origin);
	const activeOriginRaw = asStr(r.active_origin);
	const switcherUrlRaw = asStr(r.switcher_url);
	if (
		domainRaw === undefined ||
		originRaw === undefined ||
		activeOriginRaw === undefined ||
		switcherUrlRaw === undefined
	) {
		return undefined;
	}
	const domain = domainRaw.trim();
	const origin = originRaw.trim();
	const active_origin = activeOriginRaw.trim();
	const switcher_url = switcherUrlRaw.trim();

	if (r.pending !== undefined && typeof r.pending !== 'boolean') return undefined;
	const pending = r.pending === true;

	const loopback_ip = asNonEmptyStr(r.loopback_ip);
	const dns_port = asValidPort(r.dns_port);
	const redirect_legacy_port = asValidPort(r.redirect_legacy_port);
	const ca_fingerprint = asNonEmptyStr(r.ca_fingerprint);
	const leaf_fingerprint = asNonEmptyStr(r.leaf_fingerprint);
	const headless_fallback_command = asNonEmptyStr(r.headless_fallback_command);
	const last_error = asNonEmptyStr(r.last_error);
	const issues = asStrList(r.issues)
		.map((item) => item.trim())
		.filter((item) => item.length > 0);

	return {
		enabled,
		domain,
		origin,
		active_origin,
		switcher_url,
		...(loopback_ip ? { loopback_ip } : {}),
		...(dns_port !== undefined ? { dns_port } : {}),
		...(redirect_legacy_port !== undefined ? { redirect_legacy_port } : {}),
		...(ca_fingerprint ? { ca_fingerprint } : {}),
		...(leaf_fingerprint ? { leaf_fingerprint } : {}),
		os_dns_configured,
		os_socket_activation_installed,
		os_socket_activation_active,
		os_ca_trusted,
		router_running,
		route_registered,
		...(headless_fallback_command ? { headless_fallback_command } : {}),
		pending,
		...(last_error ? { last_error } : {}),
		issues
	};
}

/** True when the shared machine-wide local ingress router and OS prerequisites are ready. */
export function isRouterReady(view: LocalDomainView): boolean {
	return (
		view.os_dns_configured &&
		view.os_socket_activation_installed &&
		view.os_socket_activation_active &&
		view.os_ca_trusted &&
		view.router_running
	);
}

/** Classifies the local domain view into the four primary UI states. */
export function classifyDomainState(view: LocalDomainView): LocalDomainState {
	if (view.pending) return 'transitioning';
	if (view.enabled) return 'enabled';
	if (isRouterReady(view)) return 'ready';
	return 'not_installed';
}

function isDnsLabel(label: string): boolean {
	if (label.length < 1 || label.length > 63) return false;
	if (label.startsWith('-') || label.endsWith('-')) return false;
	for (let i = 0; i < label.length; i++) {
		const code = label.charCodeAt(i);
		const isLower = code >= 97 && code <= 122;
		const isDigit = code >= 48 && code <= 57;
		if (!isLower && !isDigit && code !== 45) return false;
	}
	return true;
}

function isBase32MachineId(label: string): boolean {
	if (label.length !== 16) return false;
	for (let i = 0; i < label.length; i++) {
		const ch = label[i]!;
		const isLowerAlpha = ch >= 'a' && ch <= 'z';
		const isBase32Digit = ch >= '2' && ch <= '7';
		if (!isLowerAlpha && !isBase32Digit) return false;
	}
	return true;
}

function hasControlChars(text: string): boolean {
	for (let i = 0; i < text.length; i++) {
		const code = text.charCodeAt(i);
		if (code <= 31 || code === 127) return true;
	}
	return false;
}

/**
 * Allowlists safe clickable origins and Machine HQ Switcher URLs for local domain navigation.
 * Rejects arbitrary hosts, credentials, queries, fragments, and non-HTTP(S) schemes.
 */
export function safeLocalDomainUrl(raw: string | undefined): string | undefined {
	if (!raw || hasControlChars(raw)) return undefined;
	const trimmed = raw.trim();
	if (!trimmed) return undefined;

	let parsed: URL;
	try {
		parsed = new URL(trimmed);
	} catch {
		return undefined;
	}
	if (parsed.username || parsed.password || parsed.search || parsed.hash) return undefined;

	const host = parsed.hostname.toLowerCase();
	const path = parsed.pathname;

	if (parsed.protocol === 'http:') {
		if (host !== '127.0.0.1' && host !== 'localhost') return undefined;
		if (path !== '/') return undefined;
		return parsed.origin;
	}

	if (parsed.protocol !== 'https:' || parsed.port !== '') return undefined;

	if (host === 'agentic-org.internal') {
		if (path === '/') return parsed.origin;
		if (path === '/__hqs') return `${parsed.origin}/__hqs`;
		return undefined;
	}

	if (host.endsWith('.agentic-org.internal')) {
		const sub = host.slice(0, -'.agentic-org.internal'.length);
		if (sub.includes('.') || !isDnsLabel(sub) || path !== '/') return undefined;
		return parsed.origin;
	}

	const cloudSuffix = '.local.agenticorghq.com';
	if (host.endsWith(cloudSuffix)) {
		const prefix = host.slice(0, -cloudSuffix.length);
		const parts = prefix.split('.');
		if (parts.length === 1 && isBase32MachineId(parts[0]!)) {
			if (path === '/') return parsed.origin;
			if (path === '/__hqs') return `${parsed.origin}/__hqs`;
			return undefined;
		}
		if (parts.length === 2 && isDnsLabel(parts[0]!) && isBase32MachineId(parts[1]!)) {
			return path === '/' ? parsed.origin : undefined;
		}
	}

	return undefined;
}

/** Maps API errors strictly by `error.code` so server wording from shared auth handlers never leaks. */
export function describeLocalDomainError(
	error: unknown,
	fallback: string
): DescribedLocalDomainError {
	const rec = asRec(error);
	const code = typeof rec?.code === 'string' ? rec.code : undefined;
	switch (code) {
		case 'not_authorized':
			return {
				kind: 'not_authorized',
				message: 'Only the instance administrator can inspect or change local domain settings.'
			};
		case 'conflict':
			return {
				kind: 'conflict',
				message:
					'Local domain could not be changed in the current state. Re-check status and try again.'
			};
		case 'invalid_request':
			return {
				kind: 'invalid_request',
				message: 'HQ rejected the local domain request. Re-check status and try again.'
			};
		default:
			return { kind: 'unavailable', message: fallback };
	}
}

/** Removes duplicate or empty diagnostics, excluding entries already shown in `last_error`. */
export function dedupeIssues(lastError: string | undefined, issues: readonly string[]): string[] {
	const seen = new Set<string>();
	const normalizedLast = lastError?.trim();
	if (normalizedLast) seen.add(normalizedLast);
	const out: string[] = [];
	for (const raw of issues) {
		const item = raw.trim();
		if (!item || seen.has(item)) continue;
		seen.add(item);
		out.push(item);
	}
	return out;
}
