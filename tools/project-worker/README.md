# Project tools in a Podman worker

A model can read the parts of a small project it needs, apply a precise
change and run the project's approved check without constructing a shell
command. The [managed worker](../../docs/operations/managed-linux.md#use-a-project-folder)
supplies the project mount, access mode, resource limits and deadline for
each invocation. The helper has no daemon connection or persistent session.

Build `milkdrift-project` for Linux x86-64. Put the executable at
`/usr/local/bin/milkdrift-project` in the worker image. Include a regular
executable at `/usr/local/bin/milkdrift-check` for checks and an original
copy of the project at `/usr/local/share/milkdrift-baseline` for comparisons.
Keep both in the image outside the writable project. The checker receives
no arguments. It should check all required results, exit unsuccessfully if
any fail, put a concise explanation first and build in disposable scratch
space under `/tmp`. Its verdict is only as good as the checks it implements.

## Working on a file

Pass the executable and each argument as separate entries in the worker's
`argv` array. The working directory must be `/project`. For example,
`inspect src/lib.rs` returns the inventory and the contents of that file.
Use the revision printed in its header to replace the entire file, or
provide a short, unique piece of the original text to change just that part.

| Arguments after the executable | Effect |
| --- | --- |
| `inspect [PATH ...]` | List the project and show up to eight named files. Missing selections are labelled. |
| `read PATH [FIRST [COUNT]]` | Read a range starting at line 1 by default, up to 160 lines unless a count is supplied. Use `@name` for the first line containing that identifier, including comments and uses. |
| `patch PATH OLD NEW` | Replace one exact, unique occurrence. Line endings count. An empty OLD creates a missing file only. |
| `replace PATH REV NEW` | Copy only the 16 lowercase hexadecimal digits following `rev` into REV. Put the complete file text in NEW. Read again if the revision is stale. |
| `changes` | Compare names and file bytes with the image baseline. A, M and D indicate additions, modifications and deletions. |
| `check` | Run the image checker, returning its exit code and up to 4 KiB each of standard output and error. |

Paths are relative to the project or begin with `/project/`. Use existing
parent directories. The helper rejects links, special files, traversal,
control characters in names and paths over 16 components or 1,024 bytes.
Inventory covers up to 512 entries including directories. Content reads
and edited files are limited to 256 KiB each. Text edits require UTF-8.
The helper accepts up to 32 KiB of arguments. The worker's encoded command
limit can bind sooner. Replies are limited to 12 KiB, with earlier clipping
for escape-heavy text. A marker indicates omitted output. Invalid requests
and execution errors return exit 2.

File operations pin directory handles through Linux `/proc/self/fd`.
Edits stage a sibling file. Creation requires an absent destination.
Replacement rechecks the original bytes and permission bits before renaming.
The revision helps catch accidental stale edits within this image. It cannot
authenticate evidence or exclude an unrelated editor racing the final rename.
After interruption, inspect current files and any `.milkdrift-*.tmp` staging
file before trying another change.
