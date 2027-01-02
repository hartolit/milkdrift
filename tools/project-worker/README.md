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

## Build without leaving files in the project

After installing a helper with `scratch` support in the image, the operator
can enable `"temporary_builds": true` in the worker recipe. On an attached
Podman project, a model with ordinary command access can choose the build
tool and pass just `argv`. The host sets `temporary` for that action.
For a direct worker command, set the flag explicitly. This example builds
a Rust program. Choose the executable path that matches the image.

```json
{"argv":["/usr/bin/rustc","--edition","2024","main.rs","-o","./app"],"temporary":true}
```

The managed worker mounts the project read-only at `/project` for this
call. It launches `milkdrift-project scratch /PROGRAM [ARG ...]` with the
given arguments. The helper creates a private directory on the worker's
fresh `/tmp` filesystem and copies the full project into it, including
hidden files and empty directories. It preserves file bytes and ordinary
execute bits. Each copy is writable. If the project contains an existing
`app`, the build can overwrite only its copy.

Use relative paths to work in the copy. The helper sets `PWD` to that
directory and `TMPDIR`, `TMP` and `TEMP` to `/tmp`. It replaces itself
with the program, passing arguments literally. The managed worker captures
the program's exit status and output under its normal limits. Run the
build and any tests that need `./app` in the same command. Once the worker
is removed, the copy and all build products disappear. No files are
copied back. An ordinary edit belongs in a separate writable invocation.

Temporary commands require an absolute executable and at most 4,096
UTF-8 arguments including that path, totalling at most 32 KiB. The
encoded worker request may reach its limit sooner. The file and inventory
limits below apply to the entire copy, with a combined ceiling of 16 MiB
of file contents. A link, special file, oversized project or failed copy
stops the command before the program runs. Allow enough temporary space
for both the copy and the build.

Use `temporary: true` to obtain the read-only mount. Invoking `scratch`
directly cannot change the mount permissions. The helper does not exclude
concurrent edits from outside the worker. A temporary build provides
diagnostics only. The final project check still examines the submitted
files.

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
File operations accept up to 32 KiB of arguments. The worker's encoded command
limit can bind sooner. File replies are limited to 12 KiB, with earlier clipping
for escape-heavy text. A marker indicates omitted output. Invalid requests
and execution errors return exit 2.

File operations pin directory handles through Linux `/proc/self/fd`.
Edits stage a sibling file. Creation requires an absent destination.
Replacement rechecks the original bytes and permission bits before renaming.
The revision helps catch accidental stale edits within this image. It cannot
authenticate evidence or exclude an unrelated editor racing the final rename.
After interruption, inspect current files and any `.milkdrift-*.tmp` staging
file before trying another change.
