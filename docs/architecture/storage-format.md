# Data disk format, version 1 (proposed)

This is a durable format. It carries CON-001, MSG-001 and PRI-001 data across restarts and future releases. The code is `crates/store`, and `golden_bytes` in its tests holds these bytes fixed.

The disk is raw 512-byte sectors, all integers are little-endian, and nothing leaves the device. Contents are not encrypted: anyone holding the disk image can read it.

## Guarantees

- A change is on the disk, flushed, before the client gets its reply.
- Cutting power loses at most the change in progress. It is then either wholly present or wholly absent.
- Cutting power during compaction loses nothing.
- A disk that is not blank and not readable as version 1 is refused and never written.

They assume that a flushed sector stays intact and that rewriting one 512-byte sector cannot damage another. Unflushed sectors may be lost, reordered or half written. Flash with larger physical pages can break the second assumption, so this must be revisited for a real handset.

## Layout

| Sector | Content |
| --- | --- |
| 0 | Disk header |
| 1 to R | Region 0 |
| R+1 to 2R | Region 1 |

R is `(sectors - 1) / 2`, from 256 to 16,384 (8 MiB). Its value at format time is stored, so a disk image can grow later. The smallest disk is 513 sectors. More than 32,769 sectors gives no extra capacity.

**Disk header:** `LittleOS` (8 bytes), version u32 = 1, R as u32, CRC-32 of the preceding 16 bytes, zeros.

**Region header**, the first sector of a region: `FF` `REGION1` (8 bytes), generation u64, number of snapshot frames u32, CRC-32 of the preceding 20 bytes, zeros. The region with the highest valid generation is in use. The other one, the spare, normally has an all-zero header.

**Frames** follow. Each starts on a sector boundary and is padded with zeros to the next one.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | `FF` `LJ1` |
| 4 | 1 | Kind: 1 snapshot, 2 change |
| 5 | 3 | Zero |
| 8 | 8 | Generation of the region |
| 16 | 4 | Sequence: 0 for the first frame in the region, then one more each time |
| 20 | 4 | Body length, at most 65,508 |
| 24 | 4 | CRC-32 of bytes 0 to 23 and the body |
| 28 | | Body: one or more records |

CRC-32 is the IEEE 802.3 one (check value `CBF43926`). It detects accidents, not tampering. Text is UTF-8, which never contains `FF`, so a stored message cannot imitate a header.

A frame is the atomic unit. Deleting a contact and removing it from sharing are two records in one frame.

## Records

A record is a tag byte and its fields. "Short text" has a u8 byte length, "long text" a u16 byte length, and an ID list a u16 count followed by u32 IDs. Flags are 0 or 1. IDs are never 0.

| Tag | Record | Fields |
| --- | --- | --- |
| 1 | Contact | id u32, name short text, number short text |
| 2 | Delete contact | id u32 |
| 3 | Message | id u32, number short text, time u64, state u8, text long text |
| 4 | Message states | state u8, ascending ID list |
| 5 | Delete messages | ascending ID list |
| 6 | Call | id u32, number short text, kind u8, time u64, seconds u32, unseen flag |
| 7 | Delete calls | ascending ID list |
| 8 | Calls seen | none |
| 9 | Settings | language u8, large text flag, theme u8, 24-hour flag, UTC offset in minutes i16 |
| 10 | Sharing | enabled flag, interval in minutes u16, sent-before flag, last sent u64 (0 if never), ID list of recipients |
| 11 | Next ID | id u32 |

- Message state: 0 received unread, 1 received read, 2 sending, 3 sent, 4 delivered, 5 failed.
- Call kind: 0 outgoing, 1 incoming, 2 missed, 3 rejected. Language: 0 English, 1 Korean. Theme: 0 light, 1 dark, 2 terminal.
- Contact, Message and Call replace any item with the same ID. Naming an absent item has no effect.
- One counter numbers contacts, messages and calls. Next ID keeps it after the items are gone, so no ID is ever reused.
- Text limits are 40 characters for a name, 20 for a number and 600 for a message.

These bytes are separate from the message codec in `proto`, so either can change alone.

## Reading

1. Another version in the disk header: refuse as unsupported.
2. No valid disk header or no valid region header: format if the disk is blank, otherwise refuse as corrupt. Blank means that every byte is zero or is what formatting would have put there, which also completes an interrupted format.
3. Replay the snapshot frames counted in the region header. They were durable before it was written, so a bad one means damage: refuse.
4. Replay change frames until one is not valid with the next sequence number. That is the end: an interrupted write leaves exactly this.
5. If a later change frame of this generation is intact, the bad one was not the last, so acknowledged data was damaged: refuse. Damage to the very last frame looks the same as an interrupted write, and that one change is dropped.
6. A frame with a correct checksum but unknown or oversized content: refuse.

Read errors are reported as errors, never as damage. Opening a formatted disk writes nothing.

## Writing

**Change.** Make sure the spare header is zero, write the frame after the last one, flush. A sector holding acknowledged data is not written again while its region is in use, so a torn write cannot harm it. The cost is at least one sector per change.

**Compaction**, when a change does not fit:

1. Zero the spare header if necessary, and flush.
2. Write the whole state to the spare region as snapshot frames of up to 32 KiB with the next generation. Flush.
3. Write the spare region's header. Flush. This is the switch.
4. Zero the old region's header before the next change.

Step 1 matters after an error in step 3: the new header might have reached the disk, and later changes in the old region would then be ignored. Snapshot and change frames have different kinds so that leftovers of an abandoned snapshot are never read as changes.

**Errors.** After a failed change the store erases its first sector, retrying on each later request, and keeps its memory as it was. If the disk stays unusable until power is lost, a change reported as failed can still appear after the restart.

## Capacity

A quarter of the region is kept free so that a change always fits after compaction. The rest, less worst-case framing, is shared:

- total = floor(0.75 × (R − 1) × 512 / 32,768) × 30,242 − 2,027, at most 4 MiB
- calls get a sixteenth of the total, at most 50,000 bytes. Contacts and messages get the remainder.

| Disk | Contacts and messages | Calls |
| --- | --- | --- |
| 513 sectors (256.5 KiB) | 54,804 bytes | 3,653 bytes |
| 16 MiB or more | 4,144,304 bytes | 50,000 bytes |

A message takes 17 bytes plus its number and text, a contact 7 plus name and number, a call 20 plus number. Separate limits are 500 contacts, 10,000 messages and 500 calls.

When full, new messages and contacts are refused with `Full`, and nothing is deleted to make room. The phone service must then not acknowledge an incoming SMS. A new call removes the calls saved first. Deleting, changing states, settings and sharing always work.

## Conversations

Grouping is computed on reading and is not part of the format. `crates/store/src/threads.rs` states the rule. In short, numbers match exactly, except that a national number of at least eight digits joins the one stored international number that ends in it after a known country code. If numbers from two countries fit, it stays separate.

Country codes come from the ITU-T [List of Recommendation ITU-T E.164 assigned country codes](https://www.itu.int/dms_pub/itu-t/opb/sp/t-sp-e.164d-2016-pdf-e.pdf), position on 15 December 2016, SHA-256 `c52a37282b51777656f18b5200de3433b8af5985384037d4c5dd963424955ce2`.

## Compatibility rules

- The disk header's magic and version field keep their place in every future version.
- Version 1 never changes meaning. A new tag, state, field or larger limit needs a new version, because existing software must refuse what it would misread.
- Newer software reads version 1 or upgrades it. An upgrade must be crash-safe and must leave the version 1 data intact until it has finished.
- Exception, made before any release: the theme byte began as a dark flag, and value 2 was added without a new version. Records with 0 or 1 keep their meaning. Development builds from before then refuse a disk set to the terminal theme.
- Older software refuses newer disks and leaves them untouched.
- Tag numbers are never reused.
