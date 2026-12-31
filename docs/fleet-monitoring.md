# Fleet monitoring: formats and rules for the view of several PCs

Version: **v0.1 / DRAFT for operator review.** Date: 2026-12-31.

**Status: proposed. Nothing in this document is on `main`.** It is the proposed contract for phase [P7a](rearchitecture/specification.md#195-p7a-the-view-of-several-pcs-earlier-than-the-rest-of-fleet) of the Rust version. The formats and most rules come from a working Python model, draft PR #45, which is a reference and is not merged. The purpose and the rules OBS-01 to OBS-10 are in [Fleet, observed runs](fleet.md#observed-runs).

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Where a PC's runs come from

The Node Agent is a program of its own. It reads runs from two places:

| Source | Runs | What it gives |
|---|---|---|
| Run feed `argus-run-feed-v1` (section 4) | Runs of the Rust version | Test file name, live state, and pictures and texts when the PC shares them |
| Evidence files in project folders that a person chose on that PC | Runs of the current Python release, which has no feed | Step kinds, counts, statuses and times. The limits are in OBS-09 |

FMN-01. The Agent MUST NOT search the disk for projects. The folders are chosen on that PC, and the choice can be undone there.

FMN-02. The Agent opens evidence for reading only. It MUST NOT take the writer's lock or change anything inside a project.

## 2. Join code

`argus-` followed by base64url without padding of these bytes:

| Bytes | Content |
|---|---|
| 1 | Version, `0x01` |
| 16 | Credential identifier (the part after `BOOT-`) |
| 32 | Secret |
| 32 | SHA-256 of the Control Center's certificate in DER form |
| 2 | Port, big-endian |
| 1, then 4 each | Number of IPv4 addresses, at most 6, and the addresses |
| 1, then that many | Length of the host name, at most 63, and the name in ASCII |
| 4 | First 4 bytes of the SHA-256 of everything before |

FMN-03. White space inside a pasted code is ignored. A damaged code is refused before any connection. An unknown version byte is reported as "needs a newer version of Argus".

FMN-04. A code is valid for 10 minutes and for one PC.

The layout has no field for an IPv6 address; only a host name can lead there. **Open point:** decide this before the first Rust release writes version 1.

## 3. Link and session

- TLS 1.2 or newer. The Control Center uses a self-signed P-256 certificate, and the Node compares its exact SHA-256 with the join code. No certificate authority and no host name check take part. The certificate is valid for 20 years, because an expiry date would cut off every PC on one day and protects nothing when the exact bytes are pinned.
- **Challenge:** the Node asks for one. It is valid for 60 seconds and one use. At most 1,024 wait at a time.
- **Sign-in:** the Node signs the kind `node-session` over the monitor version, Control Center identifier, Node identifier, boot identifier, challenge and certificate digest. Because the digest is inside the signature, the answer cannot be passed on through another endpoint.
- **Token:** valid for 12 hours, kept in memory only and stored as a hash on the other side. A newer session of a PC replaces the older one.
- **Restart:** the answer names the current boot identifier. A restarted Node needs it to say which boot it replaces, or the existing boot-order rule refuses its first heartbeat.

Calls under `/fleet/v1/`: `hello`, `enroll`, `enroll/acknowledge`, `session/challenge`, `session`, `profile`, `heartbeat`, `clock/probe`, `clock/answer`, `leave`, `runs/{run_id}`, `runs/{run_id}/events`, `runs/{run_id}/frame`.

FMN-05. Every call MUST be safe to repeat. A dropped connection is then harmless.

FMN-06. An error is a JSON object with `code` and `error`. The Node acts on the code:

| Code | Meaning for the Node |
|---|---|
| `removed` | Stop for good |
| `gap` | Send again from `committed_sequence` |
| `session`, `challenge` | Sign in again |
| `rejected`, `conflict`, `too_large`, `internal` on a `runs/` call | This run was not taken; go on with the others. Try it again, and give it up after several tries once it has ended |
| The same codes on any other call, and `identity`, `busy`, `unknown` (no such call), `length_required`, `truncated` or a code not listed here | Show the reason and try again with a growing pause. Two exceptions: a rejected clock answer is dropped, and a rejected enrollment ends the join |
| `malformed` | Show "different versions of Argus, update both" |

## 4. Run feed `argus-run-feed-v1`

Each run has a private folder in the user's own Argus data, with these files:

- `alive.lock`, held with an operating-system lock as long as the run lives;
- `run.json`, written at the start;
- `outcome.json`, written after the evidence is final;
- `details.json`, `frame.jpg` and `frame.json`, only while the PC shares details.

FMN-07. A PC that belongs to no Fleet MUST NOT change in any way: no feed files, and no other bytes in the evidence. In the model, one extra reading of the clock was enough to change the golden files.

## 5. Rules that took a failure to find

FMN-08. Check the lock before reading the files. The other order can miss the last events of a run that ends in between.

FMN-09. A run whose evidence has no trusted ending is never shown as passed, even when the PC says so.

FMN-10. Write receipt times before the mirrored events. If the Control Center stops between the two, the events arrive again and the first receipt times stand.

FMN-11. Compare the digest in `frame.json` with `frame.jpg` before sending, because the two files are replaced one after the other.

FMN-12. Turning details off takes effect in three places: local files are deleted, a run in progress stops writing them, and the Control Center deletes what it had at the next contact.

FMN-13. Durations use the reporting PC's own clock, or its measured offset. Receipt times make late results look like long tests.

FMN-14. Removing a PC can happen in another process while its files are open. The clean-up is repeated the next time the Control Center meets that PC.

FMN-15. On Windows, a file cannot be replaced while it is being read, so writers retry for a moment. `SO_REUSEADDR` stays off there, or a second program could take the port.

FMN-16. A page in the background asks less often, and refreshes at once when it comes back into view.

## 6. Starting values

| What | Value |
|---|---|
| Port | 47610, open only while somebody chose to watch |
| Heartbeat; shown as offline | 10 s; after 35 s |
| Clock probe | 60 s |
| Agent looks for news | every 1 s |
| Retry | 1 s, doubling to 30 s, with a random part |
| Batch of events | 256 events or 1 MB |
| Picture | At most one a second, 1280 × 960, JPEG, 512 KB |
| Kept per PC | 200 finished runs, 500 heartbeats |
| Page | asks every 2 s |

## 7. Fixtures and open points

New golden fixtures: join code (valid, damaged, unknown version), the `node-session` signature, one request and one answer per call, the feed files, and the view made from one recorded run. The existing golden Fleet messages do not change.

Open points:

1. IPv6 in the join code (section 2).
2. At the level `progress` the test's **file name** is shared, and a name can itself say something private. Recommendation: keep it, because a list without names is of little use, and say so on the screen where a PC joins.
3. A run that is deleted on its own PC ([HIS-02](desktop-app-rules.md#2-deleting-run-history)) stays in the Control Center's copy. Recommendation: the Agent reports the deletion, and the Control Center removes its copy at the next contact, as FMN-12 does for details.
4. A limit on failed joins per address. The secret has 256 bits, so guessing is not the concern; noise in the log is.

Tested with the model on Linux: several PC processes on one machine, a killed run, restarts on both sides, and wrong, reused, expired and damaged codes. Not tested: two real machines, a firewall, a real browser or Capsule run, and installers. The join code layout was decoded independently for this document and matches.
