# Slotbook: a small Rust booking tool

Build a command-line tool for booking one meeting room. This is an ordinary coding task for a
managed worker with Git, Rust and a C linker. Keep the application under `source/slotbook`, put
human-readable results under `output/`, and leave this brief in `docs/` available for later tasks.
The daemon supplies execution and retained task results; the application owns its booking file.

Support these commands:

```text
slotbook add FILE ID START END
slotbook cancel FILE ID
slotbook list FILE
```

Use unsigned UTC minutes since the Unix epoch for `START` and `END`. A booking must have a nonempty
bounded ID and a duration of 1–1,440 minutes. Treat intervals as half-open: 60–90 and 90–120 may
coexist, while 60–91 conflicts with 90–120. Refuse duplicate IDs and overlapping active bookings.
Cancellation removes only the selected booking. Listing uses start time, then ID, for stable order.

Choose one documented, bounded file format. Refuse malformed or oversized files without replacing
them. Successful updates must survive closing and reopening the program; a rejected command must
preserve the original bytes. Explain any limit on concurrent writers instead of claiming a lock or
transaction the implementation does not provide. Use nonzero exit status and useful errors for
invalid input, conflicts and I/O failures.

Provide a Cargo project, a short README with runnable examples, and tests for adjacency, overlap,
duplicate IDs, cancellation, malformed input, rejected-write preservation and reopen. Run the tests
and record their actual result in `output/verification.txt`. Keep failures visible. Do not describe
this finite exercise as a production booking service or as proof of model quality.
