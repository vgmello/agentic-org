import { describe, expect, it } from 'vitest';
import {
	classifyDomainState,
	decodeLocalDomainView,
	dedupeIssues,
	describeLocalDomainError,
	isRouterReady,
	safeLocalDomainUrl
} from './domain-helpers';

const VALID_WIRE = {
	enabled: false,
	domain: 'app.agentic-org.internal',
	origin: 'https://app.agentic-org.internal',
	active_origin: 'http://127.0.0.1:4190',
	switcher_url: 'https://agentic-org.internal/__hqs',
	loopback_ip: '127.0.0.2',
	dns_port: 15353,
	redirect_legacy_port: 4190,
	ca_fingerprint: 'aabbcc',
	leaf_fingerprint: 'ddeeff',
	os_dns_configured: true,
	os_socket_activation_installed: true,
	os_socket_activation_active: true,
	os_ca_trusted: true,
	router_running: true,
	route_registered: false,
	headless_fallback_command: 'agentic-org domain enable',
	pending: false,
	issues: ['  first issue ', '', 'second issue']
};

describe('decodeLocalDomainView', () => {
	it('decodes full valid wire payloads and trims issues', () => {
		const decoded = decodeLocalDomainView(VALID_WIRE);
		expect(decoded).toBeDefined();
		expect(decoded?.domain).toBe('app.agentic-org.internal');
		expect(decoded?.dns_port).toBe(15353);
		expect(decoded?.issues).toEqual(['first issue', 'second issue']);
	});

	it('decodes minimal valid payloads with defaults', () => {
		const decoded = decodeLocalDomainView({
			enabled: true,
			domain: 'lab.agentic-org.internal',
			origin: 'https://lab.agentic-org.internal',
			active_origin: 'https://lab.agentic-org.internal',
			switcher_url: 'https://agentic-org.internal/__hqs',
			os_dns_configured: true,
			os_socket_activation_installed: true,
			os_socket_activation_active: true,
			os_ca_trusted: true,
			router_running: true,
			route_registered: true
		});
		expect(decoded).toBeDefined();
		expect(decoded?.pending).toBe(false);
		expect(decoded?.issues).toEqual([]);
	});

	it('decodes backend empty domain/origin/active_origin views with diagnostic issues', () => {
		const decoded = decodeLocalDomainView({
			...VALID_WIRE,
			domain: '',
			origin: '',
			active_origin: '',
			issues: ['Instance name "app" is reserved.']
		});
		expect(decoded).toBeDefined();
		expect(decoded?.domain).toBe('');
		expect(decoded?.origin).toBe('');
		expect(decoded?.active_origin).toBe('');
		expect(decoded?.issues).toEqual(['Instance name "app" is reserved.']);
	});

	it('rejects missing required fields or invalid pending types', () => {
		expect(decodeLocalDomainView(null)).toBeUndefined();
		expect(decodeLocalDomainView({ ...VALID_WIRE, domain: 123 })).toBeUndefined();
		expect(decodeLocalDomainView({ ...VALID_WIRE, router_running: 'yes' })).toBeUndefined();
		expect(decodeLocalDomainView({ ...VALID_WIRE, pending: 'true' })).toBeUndefined();
	});

	it('drops out-of-range optional port numbers safely', () => {
		const decoded = decodeLocalDomainView({
			...VALID_WIRE,
			dns_port: 0,
			redirect_legacy_port: 70000
		});
		expect(decoded?.dns_port).toBeUndefined();
		expect(decoded?.redirect_legacy_port).toBeUndefined();
	});
});

describe('isRouterReady and classifyDomainState', () => {
	it('classifies all four states accurately', () => {
		const ready = decodeLocalDomainView(VALID_WIRE)!;
		expect(isRouterReady(ready)).toBe(true);
		expect(classifyDomainState(ready)).toBe('ready');

		const notInstalled = { ...ready, os_ca_trusted: false };
		expect(isRouterReady(notInstalled)).toBe(false);
		expect(classifyDomainState(notInstalled)).toBe('not_installed');

		expect(classifyDomainState({ ...ready, enabled: true, route_registered: true })).toBe(
			'enabled'
		);
		expect(classifyDomainState({ ...ready, enabled: true, pending: true })).toBe('transitioning');
	});
});

describe('safeLocalDomainUrl', () => {
	it('allows expected local ingress, cloud local domain, and loopback origins', () => {
		expect(safeLocalDomainUrl('https://agentic-org.internal')).toBe('https://agentic-org.internal');
		expect(safeLocalDomainUrl('https://agentic-org.internal/__hqs')).toBe(
			'https://agentic-org.internal/__hqs'
		);
		expect(safeLocalDomainUrl('https://app.agentic-org.internal')).toBe(
			'https://app.agentic-org.internal'
		);
		expect(safeLocalDomainUrl('https://lab-2.agentic-org.internal/')).toBe(
			'https://lab-2.agentic-org.internal'
		);
		expect(safeLocalDomainUrl('https://abcdefghijklmnop.local.agenticorghq.com/__hqs')).toBe(
			'https://abcdefghijklmnop.local.agenticorghq.com/__hqs'
		);
		expect(safeLocalDomainUrl('https://app.abcdefgh234567ab.local.agenticorghq.com')).toBe(
			'https://app.abcdefgh234567ab.local.agenticorghq.com'
		);
		expect(safeLocalDomainUrl('http://127.0.0.1:4190')).toBe('http://127.0.0.1:4190');
		expect(safeLocalDomainUrl('http://localhost:4190/')).toBe('http://localhost:4190');
	});

	it('rejects unsafe schemes, arbitrary hosts, credentials, queries, and invalid paths', () => {
		expect(safeLocalDomainUrl('javascript:alert(1)')).toBeUndefined();
		expect(safeLocalDomainUrl('data:text/html,hi')).toBeUndefined();
		expect(safeLocalDomainUrl('https://evil.example.com')).toBeUndefined();
		expect(safeLocalDomainUrl('https://user:pass@app.agentic-org.internal')).toBeUndefined();
		expect(safeLocalDomainUrl('https://app.agentic-org.internal/?x=1')).toBeUndefined();
		expect(safeLocalDomainUrl('https://app.agentic-org.internal/#hash')).toBeUndefined();
		expect(safeLocalDomainUrl('https://a.b.agentic-org.internal')).toBeUndefined();
		expect(safeLocalDomainUrl('https://app.agentic-org.internal/__hqs')).toBeUndefined();
		expect(safeLocalDomainUrl('https://app.agentic-org.internal:8443')).toBeUndefined();
		expect(safeLocalDomainUrl('http://app.agentic-org.internal')).toBeUndefined();
		expect(safeLocalDomainUrl('https://bad1890id.local.agenticorghq.com')).toBeUndefined();
		expect(safeLocalDomainUrl('https://app.agentic-org.internal\n')).toBeUndefined();
	});
});

describe('describeLocalDomainError and dedupeIssues', () => {
	it('maps errors strictly by code without leaking HTTPS copy from shared auth handlers', () => {
		const notAuth = describeLocalDomainError(
			{
				source: 'api',
				code: 'not_authorized',
				message: 'Only the instance administrator can configure HTTPS.'
			},
			'Fallback'
		);
		expect(notAuth.kind).toBe('not_authorized');
		expect(notAuth.message).not.toContain('HTTPS');
		expect(notAuth.message).toContain('local domain');

		expect(describeLocalDomainError({ code: 'conflict' }, 'Fallback').kind).toBe('conflict');
		expect(describeLocalDomainError({ code: 'invalid_request' }, 'Fallback').kind).toBe(
			'invalid_request'
		);
		expect(describeLocalDomainError(new Error('boom'), 'Fallback')).toEqual({
			kind: 'unavailable',
			message: 'Fallback'
		});
	});

	it('deduplicates issues against last_error and each other', () => {
		expect(
			dedupeIssues('Router stopped', ['Router stopped', 'DNS missing', 'DNS missing', ''])
		).toEqual(['DNS missing']);
	});
});
