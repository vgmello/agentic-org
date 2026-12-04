# HQ linking wire contract

The HQ client and Agentic Org Cloud use this v1 contract for signed HTTPS
requests and the browser authorization entry. Pin one repository revision
for the schemas, route map and all fixtures.

| Artifact | Contents |
| --- | --- |
| `schemas/v1/hq-linking.schema.json` | Draft 2020-12 schemas for bodies and parameters |
| `schemas/v1/routes.json` | Methods, paths, authentication, statuses and named schema references |
| `test-vectors/v1/wire.json` | Shared shape examples and invalid raw JSON |
| `test-vectors/v1/http-signatures.json` | HTTP messages, expected signature bases and authentication outcomes |
| `test-vectors/v1/registration-proofs.json` | Signed bytes, endpoint keys and proof outcomes |
| `test-vectors/v1/lifecycle.json` | State and operation sequences for the consumer integration suites |

## Encoding

Pass the original bytes to `org_cloud_proto::decode_json` in Rust. Reject
malformed UTF-8, BOMs, unpaired surrogate escapes and repeated object members,
including names that become identical after escape decoding. Integer fields
use an unsigned decimal JSON token without a fractional form, exponent or
negative zero. Apply those lexical rules before value-level validation.
Optional fields are omitted. Explicit null and unknown request or success
fields are invalid. Unknown error codes remain failures.

Times named `*_at`, `*_until`, and `server_time` use Unix seconds and fit
in a JSON safe integer after multiplying by 1,000. The server expires a
record at the instant its deadline is reached. Durations use seconds.
`expires_in` and `interval` are positive on a device offer. A rate limit
returns `retry_after`. A `limit_reached` error names the limit.

Fields marked as URLs carry ASCII wire values. For the PAR callback the
authority must be validated as a URL, with a path exactly
`/cloud-link/callback`, without user information, query or fragment.
Accept HTTPS; HTTP is limited to loopback, private IP literals in 10/8,
172.16/12, 192.168/16, 100.64/10, fc00::/7 or fe80::/10, and single-label
local names or names under `.local`, `.lan`, `.internal`, `.home.arpa`
or `.ts.net`. The authorization page displays the return host and warns
on a public host. The URL shape checks do not replace the server's
authority and network policy.

On an otherwise valid signed PAR, a string callback URI that fails the URI
shape or return-host policy gets `400 invalid_redirect_uri`. A missing
or non-string field gets `400 invalid_request`.

## Signed requests

- Use [RFC 9421](https://www.rfc-editor.org/rfc/rfc9421.html) with Ed25519.
  The labels in both dictionaries are exactly `hq`, or `old` and `new`
  for rotation. Labels are unique even across combined field values. Reject
  repeated parameters and mismatched or extra members. Encode each
  `Signature` member as exactly 64 bytes in canonical padded Base64.
- Use strict Ed25519 verification for HTTP signatures and for endpoint
  registration proofs. Require a canonical Edwards point encoding for
  the public key and reject small-order public keys and signature points.
  Require canonical signature point and scalar encodings. The Rust
  conformance verifier uses the same strict signature check as iroh.
- Cover `@method`, `@target-uri`, and for requests with a JSON body,
  `content-digest`, in that order. Parameters in order are `alg="ed25519"`,
  `keyid` (64 lowercase endpoint hex digits), `created` (Unix seconds), and
  `nonce` (canonical unpadded base64url of 16 random bytes). Sign the base
  with LF separators and no final LF. Parse the component list and
  parameters before canonical serialization. Spaces allowed by Structured
  Fields and leading zeroes on `created` preserve the canonical base.
- For [RFC 9530](https://www.rfc-editor.org/rfc/rfc9530.html) send one
  `sha-256` Content-Digest member, without parameters and with padded
  Base64. Hash the original body bytes including whitespace. Body-bearing
  requests send one `application/json` Content-Type with optional media type
  parameters. The receiver verifies one complete media type in the header
  value after platform normalization. A bodyless route accepts neither bytes
  nor a Content-Digest field.
- The HQ signs the literal route at the configured HTTPS API origin.
  Signed routes accept no query or fragment. Verification and dispatch use
  the same HTTPS URI as received by the service after platform normalization.
  Reject noncanonical equivalents still visible at that boundary. Alternate
  raw requests that normalize to the same operation select the same inputs.
  Forwarded authority and scheme do not determine the signed target.
- Authenticate the entire message before atomically claiming the nonce under
  the authorizing key and before business effects. Freshness allows 300
  seconds of skew in either direction, inclusive. The nonce stays claimed
  through the last admissible second. Prune at or after `created + 301` on
  the same durable nondecreasing clock used for the claim. Recheck freshness
  inside the claim. If the checked expiry cannot fit storage time, return
  `503 unavailable` without claiming the nonce or applying the operation.
  Advance the durable clock floor before pruning. Retirement
  and revert keep existing claims. An authenticated attempt consumes its nonce
  even if the operation fails. Retry with a fresh signature and nonce.
- The rotation countersignature uses the distinct key named in the JSON body,
  with identical method, URI, digest, creation time and nonce. The active old
  key authorizes the request, so the service claims the nonce once under that
  key and checks the current link again in the mutation transaction.

Send signed API responses with `Cache-Control: no-store` and bypass the edge
cache. Browser consent and callbacks also send `Referrer-Policy: no-referrer`.
Redact signatures, linking credentials and callback query values in logs.
Only the browser flows carry authorization handles, callback code and state,
or a device user code in their designated URL parameters.

## Linking and recovery

The PAR and device start body must name the verified HQ signer in
`hq_endpoint_id`. A mismatch returns `401 invalid_signature` before any
grant is created. PAR is valid for 300 seconds. The browser GET accepts
exactly one decoded `request_uri` and redirects to sign-in or renders
consent at the accounts origin. For consent, require a verified email and
show the HQ name when supplied, short HQ key, return host with a warning
for public hosts, and the account's plan usage. Return generic 400 HTML
for malformed or unknown handles, 410 HTML for a known expired handle, and
403 HTML for a live denied handle.
Confirmation in the authenticated consent session atomically marks the
grant approved and issues one single-use, 60-second code bound to the PAR,
exact return URI and initiating key. The 303 Location uses that return
URI and carries exactly one `code` and one `state`, echoing the original
PAR state. Approval and denial compete for one atomic transition from
pending. A winning denial closes the PAR and returns generic 403 HTML.
A later approval also returns 403 when denial won. If approval won,
later denial has no effect and returns 403. An approval retry in the
original session can receive the same 303 while its code is valid and
unused. Other retries receive 403.
Count decoded query parameters before schema validation to reject
duplicates in both the consent request and HQ callback. The token request
binds PKCE S256 to the grant.
Both device verification URLs must use the configured accounts origin.
Validate that origin before presenting either link. `verification_uri_complete` prefills the exact `user_code` in the
offer. Send `device_code` only in the signed poll body to the API origin.
The signed device poll is bound to its initiating key. A `slow_down` adds
five seconds to the polling interval for this and subsequent polls, with
any larger `retry_after` observed as well.
[PKCE](https://www.rfc-editor.org/rfc/rfc7636.html) ·
[Device grant pacing](https://www.rfc-editor.org/rfc/rfc8628.html#section-3.5)

Both redemption routes return `400 invalid_grant` for unknown or consumed
credentials or a different signer. The token route also uses that error
for an expired code or incorrect PKCE verifier. A bound device poll
returns `400 expired_token` for a known unused expired device grant.
Approval capacity refusals on either route return `403 limit_reached`
with `limit` set to `linked_hqs`. If the account has lost eligibility after
consent, return `400 invalid_grant`. When there is no unresolved hold,
both refusals consume the grant and record its terminal outcome atomically,
as `limit_reached` or `cancelled` respectively, for status recovery using
the grant ID. If capacity or eligibility changes, begin a fresh grant.

A grant's public correlation ID conveys no authority. Only an exact
`last_link_attempt.grant_id` match can recover a lost result. An earlier
completed result does not prove the link is still active. Use the current
status to distinguish an active link, pending hold and completed-then-unlinked
result. The linked status counts have distinct scopes. `linked_hqs` covers all
active links owned by the current account. `office_endpoints` covers this
HQ's active and unexpired pending offices. `enrollment_endpoints` covers its
unexpired enrollment entries. `registrations_per_day` covers its committed
registrations since the start of the current UTC day.

Account details describe only a current link. Status exposes no
prospective or previous account. Disabled and blocked links carry the
reason in `relay_status` and return an empty relay list.

Relinking to another account starts a 72-hour hold. After unlink, the
service remembers the previous account for 30 days and applies the same
hold to a different account during that time.

Consumption, key and account eligibility, capacity, link or hold and the
correlated outcome commit together. Hold resolution rechecks the target
account's eligibility and capacity and the current actor's control in the
transfer transaction. If the target is no longer eligible, cancel the hold
and keep ownership unchanged. If the target is at capacity, preserve
ownership and record a limit result. A due hold remains pending until an
atomic resolution, even after `hold_until`. Both redemption routes refuse
a distinct approved grant while that history still has a pending hold with
`400 invalid_grant`. Terminally consume that otherwise redeemable grant in
the transaction that checks the pending hold, and keep the hold and its
original grant ID.
Account approval and cancellation match the specific hold, controlling
account and current key in the resolution transaction. The current key can
read the pending outcome until it resolves. A completed outcome is
available for 72 hours or until a later attempt records another outcome.
Rotation and revert carry a live hold and its correlation with the
restored or new key.

## Rotation and registrations

Rotation preserves the old key for relay admission for up to 30 days. It never
authorizes old-key API requests. A key belongs to at most one immutable link
history, ever. Rotation rejects a candidate already linked or present in any
link's history, including the same link's retired keys, with `409 key_in_use`.
Key history survives unlink and account deletion. A retired key (any history
key other than its current key) can never link again; PAR, device start and
device poll refuse it with `409 key_rotated_away`.

Linked status includes `previous_hq` only while its previous-key admission
overlap is active. Independently, only the current key can see `last_rotation`.
Its `from_endpoint_id` remains available after overlap ends or the HQ unlinks.
Recover a lost rotation only when that value matches the intended old key and
the candidate key authenticated the status call. Retain the confirmed key for
relink if the status is unlinked. A reverted or retired candidate requires no automatic
rotation retry.

On a linked HQ, rotation and revert atomically move the link and all
its live office and enrollment placements to the restored or new current
key. Registrations under other HQs stay independent, including those for
the same endpoint. Verify the actor and current key again inside the
mutation. Unlink removes the link and all its registrations in one
commit and publishes their admission removals. The key history and
applicable takeover controls survive, and repeat unlink by the same
unretired key returns 204.

Only one rotation is pending while the account can revert or an old-key
relay overlap is active. Removing overlap admission leaves the account's
72-hour revert authority and does not reset that guard through unlink
or relink. Revert of an unlinked HQ restores the prior history pointer and
rebinds a live hold and its outcome. It restores no admission or active link.
Check the current key, controlling account and live hold in any revert or
hold-resolution transaction. A transfer removes the former account's control.
The previous account retains its post-unlink hold rights and any remaining
rotation revert right until a transfer or their expiry.

The registration proof signature is Ed25519 over the ASCII domain
`agentic-org/relay-registration/v1`, the nominated HQ's raw 32-byte endpoint
ID, the path endpoint's raw 32-byte ID, and a single kind byte (1 office,
2 enrollment). Verify with the path key. The nominated HQ key must belong to
this link's key history. Encode the 64-byte signature as canonical unpadded
base64url. Every creation or recreation needs proof. An update can omit it;
if provided it must verify. On an otherwise valid request from the active
HQ, an invalid supplied proof, even one with a malformed value or explicit
null, gets `403 invalid_registration_proof`. A missing proof on creation
or recreation gets the same result. Check the proof separately from general
body shape errors so HQ can stop retrying and request re-enrollment.
Promotion to active office clears expiry. Require a deadline strictly
after authoritative server time inside the mutation for pending offices
and all enrollment placements. An elapsed deadline gets
`400 invalid_request` and commits no placement or charge.

PUT and DELETE endpoint operations recheck the eligible active account
and its current HQ key inside the mutation. Both return `403 hq_not_linked`
when the link is absent, its account is disabled, or its HQ key is blocked.
GET status carries the specific eligibility reason for an existing link.
Scope every registration read or write to that link and the endpoint in
the path. A PUT against that link's active previous-HQ admission entry is
managed by rotation and returns `409 rotation_managed`. An authorized DELETE
can remove its previous HQ overlap early, and removing an absent entry is a
successful no-op. After overlap removal, linked status omits `previous_hq`. The account's revert
window and key history survive either outcome. Report kind changes and
active-to-pending downgrades with their designated conflict codes.

Charge one daily registration for each committed creation or recreation.
Retrying a committed request against the same existing placement and
promoting an office incur no extra charge. The creation, charge and admission
changelog entry commit together. The UTC-day count follows the same immutable link
history across rekey, revert, unlink, relink and account transfer.

## Running the checks

`cargo test --locked -p org-cloud-proto` exercises the typed wire examples
and independently reconstructs and checks the signature and proof vectors.

The separate Draft 2020-12 check uses the pinned Python packages in
`tests/schema-requirements.txt`. Install them in a disposable environment
before running `python3 crates/org-cloud-proto/tests/check_schemas.py`.
The Worker runs the same wire and signature fixtures through its actual
local request boundary. The lifecycle file identifies the required setup,
requests and assertions for both client and Worker integration suites.
Values prefixed with `$` in expected bodies refer to scenario IDs such as
`$A` for the original HQ key and `$G` for the grant being exercised.
