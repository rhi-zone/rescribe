# ansi-fmt, second review

Paths are relative to crates/formats/ansi-fmt/src/ unless noted. "Run" means a small program in r2in/ linked with rustc
against the harness's prebuilt ansi-fmt library (21:42, newer than every source file). No cargo command was run.
References, in xterm-ref/: xterm's ctlseqs.txt, and charproc.c, cursor.c, misc.c and VTPrsTbl.c from the xterm-snapshots
repository, because ctlseqs doesn't say what DECSC saves or how the two screens share it.

## Must fix

1. **The 64 KiB cut turns real OSC sequences into visible text, with no warning.** scan.rs:24, :373.
   An overlong OSC gives up only `ESC ]`; the rest is read as text. iTerm2 inline images are one OSC
   (`ESC ] 1337 ; File=...:<base64> BEL`), and iTerm2's documentation gives a limit of 1,048,576 bytes for a sequence, so a
   normal image is over the cut. OSC 52 (clipboard) has the same form.
   Run: `strip_ansi("before ESC]1337;File=inline=1:<100,000 base64 chars> BEL after")` returns 100,030 characters; with
   60,000 it returns the expected 11. `rescribe::parse` of such an image gives a text node of 100,019 characters and 0
   warnings: read.rs:29 drops every diagnostic but unknown-sgr because "everything else is kept as raw content", which
   isn't true here.
   The bytes still round-trip, so the harness can't see it. The old unbounded buffering read these correctly, so the fix for
   finding 1 introduced this.
   The comment on MAX_PENDING justifies the value by OSC 8 URLs only. Options:
   - Deliver an overlong OSC in parts, as DCS already is. Memory stays bounded and nothing becomes text. Cost: a stray
     `ESC ]` hides all text up to the next ESC, BEL or excluded control once it is past the cut, as `ESC P` does today.
   - A separate OSC limit of at least 1 MiB. Simple; a stray `ESC ]` then withholds up to 1 MiB.
   SOS, PM and APC share the code path. Add a test with a long OSC 1337 whichever is chosen: the current tests
   (batch.rs `nothing_is_held_back_without_limit`) only check that memory is bounded and pin the misreading as correct.

2. **`CSI s` / `CSI u` don't restore the rendition; in xterm they do.** ast.rs:63 ("the position only"), style.rs `observe`,
   scan.rs:331-339.
   xterm handles SCOSC with the same `CursorSave` as DECSC, and SCORC falls through to the DECRC case
   (charproc.c:4935-4970). ctlseqs only says "Save cursor" and "Restore cursor".
   Run: `ESC[1m ESC[s ESC[0m ESC[u x` gives a plain x; xterm shows it bold. The two also share one slot, so `ESC 7 ... ESC[u`
   is wrong too. This predates the fixes, but they set out to follow xterm. Either follow it (both forms use save/restore;
   `CursorSaveForm` then only records the spelling) or document the difference; the present comment is wrong for xterm.

## xterm rules written from memory

| Rule in style.rs | ctlseqs | xterm source | Result |
|---|---|---|---|
| ?1048 h/l save, restore | as DECSC/DECRC | same | right |
| ?1049 h: save, then switch; l: switch, then restore | same order | charproc.c:7825 | right |
| ?47, ?1047 switch without saving | same | same | right |
| one saved cursor per screen | not stated | cursor.c:441, `sc[whichBuf]` | right |
| restore without a save gives defaults | not stated | cursor.c:486 | right |
| DECSTR resets and overwrites the saved cursor of the current screen | not stated | charproc.c:14644 on | right |
| XTPUSHSGR limit 10, extra pushes counted | "limited to 10 levels" | misc.c:8169, 8243 | right |
| `#p`, `#q` aliases | yes | - | right |
| XTPUSHSGR with parameters: pop changes nothing | restores the listed attributes | misc.c, POP_FLAG | **wrong**, item 3 |
| RIS clears the SGR stack | not stated | only push and pop use `saved_sgr` | differs, harmless |

Not followed: `?1046 l` (leaves the alternate screen) and XTSAVE/XTRESTORE of 1048 and 1049. Both rare.

3. **Should fix: a partial push is ignored on pop.** style.rs, `pushed`. `ESC[1m ESC[1#{ ESC[0m ESC[#} x` gives a plain x (run);
   ctlseqs lists 1 as bold, so x is bold. The comment says so openly, but text gets the wrong style with no diagnostic. A
   mask of the 11 listed parameters fixes it. No test covers it.

## Declining finding 9 (a C0 control inside a CSI)

The finding is right about terminals: xterm's CSI table runs BS, HT, LF, VT, FF, CR, BEL, SO and SI and stays in the sequence
(VTPrsTbl.c:477). Declining is still reasonable: the control would have to be reported before the sequence it is inside,
so a flat list of nodes couldn't write the bytes back in order without a new node type, and such input is rare in files.
But:
- The reason is written nowhere in the crate. Put it at `control_sequence`.
- `ESC[1 LF m` leaves a visible `m`, and rescribe::parse gives 0 warnings (run). Pass `ansi::malformed-escape` on as a
  warning; it is the same filter as in item 1.
parse.rs `a_malformed_sequence_does_not_swallow_what_follows` pins the behavior.

## The first findings

| # | Fixed | Guarded by |
|---|---|---|
| 1 unbounded buffering | yes, but see item 1 above | batch.rs tests for all introducers and text |
| 2 C1 controls | yes: writer, `strip_ansi`, reader and docs | unit tests, `adv-c1-character`, `escape-injection` |
| 3 footnote labels | yes | unit test only; the `footnote` fixture covers an unlabeled inline note, not this case |
| 4 table cell paragraphs, colspan | yes, with warnings | unit test, `table-cell-paragraphs` |
| 5 background on erases | yes, also ECH, ICH, DCH, IL, DL, SU, SD | unit tests, `erase-with-background` |
| OSC 8 encoding | yes, all but bytes 32-126 | unit test, `link-non-ascii` |
| OSC 8 instead of a visible URL | documented in rescribe.rs; still the user's decision | `link` |
| 6 link without text | yes | unit test, `rare-hyperlink-empty` |
| 7 dropped properties | yes for blocks and cells | unit test (alignment) |
| 8 tree built from events | yes, `NodeSink` implements `Sink` directly | review only |
| 9 C0 inside CSI | declined | see above |
| 10 1048, 1049, XTPUSHSGR | yes, apart from item 3 | unit test, two fixtures |
| fixtures | policies labeled, missing ones added, weak writer ones strengthened | - |

## Minor

- batch.rs:5-7 says that for any other overlong sequence "what follows its introducer is read as text". That is true for
  control strings; an overlong CSI or ESC sequence gives up its first 64 KiB as one raw escape.
- A footnote definition without a label, as a block, is written `[] n` (run). The inline arm handles a missing label.
- `ESC P` without an end is text below 64 KiB and hidden data above it. Consistent with the documented policy, but worth a
  sentence at StringPart.

## Verdict: commit after fixes

Items 1 and 2. Item 1 is a regression that corrupts real terminal recordings in `strip_ansi` and in conversion. Item 3 and the
warnings are small and belong in the same change.
