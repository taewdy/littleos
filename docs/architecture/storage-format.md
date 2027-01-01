# Data disk format, version 1 (proposed)

This is a durable format. It carries CON-001, MSG-001 and PRI-001 data across restarts and future releases. The code is `crates/store`, and `golden_bytes` in its tests holds these bytes fixed.

The disk is raw 512-byte sectors, all integers are little-endian, and nothing leaves the device. Contents are not encrypted: anyone holding the disk image can read it.

## Guarantees

- A change is on the disk, flushed, before the client gets its reply.
- Cutting power loses at most the change in progress. It is then either wholly present or wholly absent.
- Cutting power during compaction loses nothing.
- Damage to one sector costs at most the frame it belongs to: one change, or up to 32 KiB of a snapshot. Everything else stays readable and the phone stays usable. The disk header is the exception: see Recovery.
- A change to the sharing policy survives damage to any one sector after it, or sharing is off.
- A disk that is not blank and not recognisable as version 1 is refused and never written.

The first three assume that a flushed sector stays intact and that rewriting one 512-byte sector cannot damage another. Unflushed sectors may be lost, reordered or half written. Flash with larger physical pages can break the second assumption, so this must be revisited for a real handset.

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
| 28 | | Body: one or more records, or none in a marker |

CRC-32 is the IEEE 802.3 one (check value `CBF43926`). It detects accidents, not tampering. Text is UTF-8, which never contains `FF`, so a stored message cannot imitate a header.

A frame is the atomic unit. Deleting a contact, or changing its number, and removing it from sharing are two records in one frame.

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
| 10 | Sharing, old form | enabled flag, interval in minutes u16, last tried (flag, then u64), ID list of recipients |
| 11 | Next ID | id u32 |
| 12 | Recovery | unacknowledged flag, generation of the damaged region u64 (0 if none is kept) |
| 13 | Home country | country calling code u16, not 0 |
| 14 | Sharing | enabled flag, interval in minutes u16, last tried (flag, then u64), last sent (flag, then u64), ID list of recipients |

- Message state: 0 received unread, 1 received read, 2 sending, 3 sent, 4 delivered, 5 failed.
- Call kind: 0 outgoing, 1 incoming, 2 missed, 3 rejected. Language: 0 English, 1 Korean. Theme: 0 light, 1 dark, 2 terminal.
- Contact, Message and Call replace any item with the same ID. Naming an absent item has no effect.
- One counter numbers contacts, messages and calls. Next ID keeps it after the items are gone, so no ID is ever reused.
- Last tried is written before texts are sent. Last sent means that the network accepted one of them. A flag of 0 means never, and then the time is 0.
- Record 10 is read but no longer written. Its one time was called last sent but was written before sending, so it is read as last tried, with last sent empty.
- A snapshot leaves out records 12 and 13 while there is nothing to say.
- Text limits are 40 characters for a name, 20 for a number and 600 for a message.

These bytes are separate from the message codec in `proto`, so either can change alone.

## Reading

1. Another version in the disk header: refuse as unsupported.
2. No valid disk header or no valid region header: format if the disk is blank. Otherwise recover if the disk is ours, and refuse it as corrupt if not. It is ours if the disk header is valid, or if a region header is valid and the disk header either has version 1 or is all zero. Blank means that every byte is zero or is what formatting would have put there, which also completes an interrupted format.
3. Replay the snapshot frames counted in the region header. They were durable before it was written, so a bad one means damage: recover.
4. Flush first, so that everything read is durable even if only the service was restarted. Then replay change frames until one is not valid with the next sequence number. That is the end: an interrupted write leaves exactly this.
5. If a later change frame of this generation is intact, the bad one was not the last, so acknowledged data was damaged: recover. A marker counts as a later change. Damage to the last change before its marker is durable looks the same as an interrupted write, and that one change is dropped without notice.
6. A frame with a correct checksum but unknown or oversized content is not damage but something newer: refuse.

Read errors are reported as errors, never as damage. Opening an undamaged disk writes nothing.

### Work per turn

The kernel ends a program that computes too long without returning to `Receive` (see [virtual-phone.md](virtual-phone.md)). A start that needs longer than that would be cut short after every restart, for ever. The time to read a disk depends on its size and contents, so opening is divided into slices, and the service returns to `Receive` between them.

- A slice ends after about 1 MiB of work. Bytes read from the disk, bytes checksummed and items moved in memory all count. This covers the blank check, replaying, the search for later frames and recovery, including false frame headers, each of which can cost a checksum of 64 KiB. No step inside a slice depends on the size of the disk. Recovery ends with one compaction, which writes at most one region.
- **A disk is formatted only after every sector of it was read in this run of the service and found blank.** Slices change when this is done, not what is checked. Nothing is written before the last sector has been read. The position is kept in memory only: a service that restarts begins again at sector 0 and never trusts an earlier check. The first sector that is not blank ends the check. Only this service can write to the disk, so a sector cannot change between slices.
- Checking only the part that version 1 uses would be faster, but is not safe. A disk above 32,769 sectors can hold somebody's data after an empty start.

Requests that arrive while the disk is being opened wait for it, but only until 1 second after opening began. After that they, and all later ones, are answered `Unavailable`, which here means "not ready yet". Nothing was saved then, and an incoming SMS is not acknowledged. When the disk is ready, every client that uses the data is notified as if everything had changed, so that it reads again at once. The second is less than the shortest time that any client waits for data, 1.5 s in the interface.

If a sector cannot be read, waiting requests get `Storage`, and the next request starts again from the beginning.

A blank disk therefore takes longer the larger it is, once: about 8 s for each GiB in QEMU. A journal with many single deletions among 10,000 messages is slow at every start until the next compaction. `programs/data/check.py --large` measures these and the longest turn.

## Recovery

1. Find every frame in both regions that has a correct checksum. Use the region with the newest change, meaning the change frame of the highest generation. A newer snapshot without changes is an unfinished compaction, or repeats the other region.
2. Replay that region's frames of that generation in order, skipping what is missing. Ignore snapshot frames beyond the count in the region header or after a change: they are left over from an abandoned compaction.
3. Turn sharing off and empty its recipient list, because the lost change may have done so.
4. Continue IDs 1,048,576 after the highest one mentioned in either region. Lost frames cannot have used that many, since each new ID takes a sector and there are at most 32,768.
5. Set the recovery record, which clients see as `recovered` until the person acknowledges it.
6. Write the result to the other region by ordinary compaction, then rewrite the disk header if that was bad.

The damaged region is not written until a later compaction needs its space, so its contents can still be examined. Its header may stay valid: if the new region's header is ever damaged, the old region is found damaged again and step 1 still finds the newest changes. An undamaged old region gets no such exception, and the next change zeroes its header as usual.

If step 6 fails, reading works, every change is refused with `Storage` and tries step 6 again first. If power is cut, the next start recovers again.

A lost frame can also have held a deletion. Deleted items can therefore come back, and there can be more than the limits allow. Then the contacts, messages or calls that were saved first are dropped until the rest fits.

What one damaged sector costs:

| Sector | Result |
| --- | --- |
| Disk header | Nothing is lost, but recovery runs. A damaged version field cannot be told from another version, so that disk is refused |
| Region header in use | Nothing is lost, but recovery runs |
| Snapshot frame | The items in it, up to 32 KiB. Next ID, settings and sharing are in the first one |
| Change frame | That change |
| Last change frame, marked | That change, and recovery runs |
| Last change frame, not marked yet | That change, without notice, as after an interrupted write |
| Marker | Nothing |
| Padding, spare region | Nothing |

The recovery is tested by `crates/store/tests/damage.rs`, which has its own reader for this format.

## Writing

**Change.** Make sure the spare header is zero, write the frame after the last one, flush. A sector holding acknowledged data is not written again while its region is in use, so a torn write cannot harm it. The cost is at least one sector per change.

**Marker.** When no request is waiting, the service writes a change frame without records after the last change and flushes it. It has the next sequence number, and the next change overwrites it. It says that the change before it was durable, because that was flushed first. A power cut can only leave the marker whole, torn, missing or replaced by the next change, and none of these looks like damage. If the marker is lost or damaged, no data is lost, only the ability to notice damage to that change. A region always keeps one sector free for it.

The marker is written after the reply and before the service sleeps, so it adds no wakeup. A request that arrives in that moment waits for one write and one flush. In a series of changes without a pause there are no markers, since each change protects the one before.

Damage to the newest change goes unnoticed only in these cases:

- The power was cut, or the service stopped, between the reply and the marker's flush, and that change was then damaged before the next start had marked it.
- The next change was interrupted while it overwrote the marker, with the same consequence.
- One fault damages both the change and the marker in the next sector.

**Sharing changes** are written twice, as two frames with the same body, each flushed before the next step. A change that is damaged before it has a marker is taken for an interrupted write, and without the copy that could undo the end of sharing. A sharing change gets no marker, since losing either copy loses nothing. Replaying both has the effect of one. If only the first can be written the change counts as made, and the copy is written as soon as the disk allows, unless another change has followed.

**Compaction**, when a change does not fit:

1. Zero the spare header if necessary, and flush.
2. Write the whole state to the spare region as snapshot frames of up to 32 KiB with the next generation. Flush.
3. Write the spare region's header. Flush. This is the switch.
4. Zero the old region's header before the next change, except after a recovery as described above.

Step 1 matters after an error in step 3: the new header might have reached the disk, and later changes in the old region would then be ignored. Snapshot and change frames have different kinds so that leftovers of an abandoned snapshot are never read as changes.

**Errors.** After a failed change the store erases its first sector, retrying on each later request, and keeps its memory as it was. If the disk stays unusable until power is lost, a change reported as failed can still appear after the restart.

## Capacity

A quarter of the region is kept free so that a change always fits after compaction. The rest, less worst-case framing, is shared:

- R here is the region size. The 2,027 bytes were the size of the largest settings, sharing and next ID records. Records 12 and 13 and the longer record 14 came later and fit into the free quarter, so that a full disk still opens.
- total = floor(0.75 × (R − 1) × 512 / 32,768) × 30,242 − 2,027, at most 4 MiB
- calls get a sixteenth of the total, at most 50,000 bytes. Contacts and messages get the remainder.

| Disk | Contacts and messages | Calls |
| --- | --- | --- |
| 513 sectors (256.5 KiB) | 54,804 bytes | 3,653 bytes |
| 16 MiB or more | 4,144,304 bytes | 50,000 bytes |

A message takes 17 bytes plus its number and text, a contact 7 plus name and number, a call 20 plus number. Separate limits are 500 contacts, 10,000 messages and 500 calls.

When full, new messages and contacts are refused with `Full`, and nothing is deleted to make room. The phone service must then not acknowledge an incoming SMS. A new call removes the calls saved first. Deleting, changing states, settings and sharing always work.

## Conversations

Grouping is computed on reading and is not part of the format. `crates/proto/src/number.rs` states the rule, which the interface uses as well. In short, numbers match exactly, except that a national number of at least eight digits joins the same number written with the home country's code. The phone service learns that country from the SIM. While it is unknown, nothing is joined.

Country codes come from the ITU-T [List of Recommendation ITU-T E.164 assigned country codes](https://www.itu.int/dms_pub/itu-t/opb/sp/t-sp-e.164d-2016-pdf-e.pdf), position on 15 December 2016, SHA-256 `c52a37282b51777656f18b5200de3433b8af5985384037d4c5dd963424955ce2`.

## Order

Lists are ordered by time and then by ID, latest first. The order is computed on reading and is not part of the format.

A stored time before 1 January 2020 (1,577,836,800) means that nobody knew the time. Usually it is 0. `is_known` in `crates/proto` decides, for the interface as well. The number is stored and returned as it was given. These were always valid values, so version 1 stays as it is.

An item with an unknown time counts as being as late as the latest known time among the items before it, meaning those with a smaller ID, or as 0 if there is none. Which items count depends on the list:

| List | An unknown time leans on |
| --- | --- |
| Messages of a conversation | Earlier messages of the same conversation |
| Conversations | All earlier messages. A conversation has the place of its last message, which is the one that its own list shows first |
| Calls | All earlier calls |

[clock.md](clock.md) gives the reason for the rule.

- IDs only grow, so a message that arrives without a known time is the last of its conversation, and that conversation is on top of the list.
- Items with known times keep the order among themselves that they always had.
- A wrong but plausible stamp, for example from 2021, is believed. That item sorts by it, below newer ones, even if it is unread.

**What can still move.** Deleting a conversation moves nothing inside another one. In these cases an item with an unknown time can change its place, because what it leaned on is gone:

- **The list of conversations, when another one is deleted.** Say four messages, each in its own conversation, have the times 10:00, 15:00, unknown and 13:00 in the order of saving. The third counts as 15:00 and is above the fourth. Once the second is deleted, the third counts as 10:00 and is below it.
- **The call list**, when the log gives up its oldest calls.
- **Any list**, when damage costs an item, when an item is saved again with another time, or when two forms of a number join because the home country became known.

It needs known times that go back. While each is at least as late as all before it, nothing else moves.

## Compatibility rules

- The disk header's magic and version field keep their place in every future version.
- A version that changes the layout or meaning of regions or frames also changes their magic bytes, so that recovery cannot mistake them for version 1.
- Version 1 never changes meaning. A new tag, state, field or larger limit needs a new version, because existing software must refuse what it would misread.
- Newer software reads version 1 or upgrades it. An upgrade must be crash-safe and must leave the version 1 data intact until it has finished.
- Exception, made before any release: the theme byte began as a dark flag, and value 2 was added without a new version. Records with 0 or 1 keep their meaning. Development builds from before then refuse a disk set to the terminal theme.
- A second exception, also before any release: records 12 and 13 were added without a new version. Disks from before then open unchanged, which `a_disk_from_before_health_still_opens` tests on the bytes of one. Development builds from before then refuse a disk with these records.
- A third exception, also before any release: record 14 replaced record 10. Old records stay readable, tested on the same bytes. Development builds from before then refuse a disk with record 14.
- Older software refuses newer disks and leaves them untouched.
- Tag numbers are never reused.
