可以。下面这段可以直接追加到现有 `Toss_AGENTS.md`，或者单独保存成 `docs/ARCHIVE_BACKEND.md`。我把**当前决策、为什么这么选、未来分卷/Zstd/LZ4 的扩展方式、Backend/Capability 设计、安全边界，以及 Agent 明确禁止做什么**都写死了，避免 Agent 自己又重新拍脑袋选技术路线。

````
# Toss Archive Subsystem — Architecture, Backend Strategy & Agent Constraints

> Status: **Architecture Decision**
>
> Scope: Toss archive subsystem, beginning with Phase 4.
>
> This document defines the intended archive architecture and constrains implementation decisions made by coding agents.
>
> If this document conflicts with a generic implementation preference, this document takes precedence for the archive subsystem.
>
> The objective is not merely to make ZIP/7z/RAR work today. The objective is to build an archive subsystem that remains small and understandable in v0.1 while allowing future support for additional archive formats, compression filters, multi-volume archives, and specialized backends without redesigning Toss Core.

---

# 1. Current Decision

For the first archive implementation:

```text
Primary Archive Backend:
    libarchive

Integration:
    vendored / reproducible
    statically linked
    feature-gated

Rust boundary:
    raw FFI
        ↓
    safe Rust wrapper
        ↓
    LibarchiveBackend
        ↓
    ArchiveBackend abstraction
        ↓
    ArchiveHandler
```

However:

> **libarchive is the first backend, not the permanent definition of Toss's archive architecture.**

Toss must not architect itself as:

```text
Toss
 ↓
libarchive
```

Instead:

```text
Toss
 ↓
ArchiveHandler
 ↓
ArchiveRouter
 ↓
ArchiveBackend
 ↓
LibarchiveBackend
```

This distinction is mandatory.

Future backends may coexist when they provide capabilities that libarchive cannot provide adequately.

For example:

```text
ArchiveRouter
     │
     ├── LibarchiveBackend
     │
     └── SevenZipBackend        [future, only if justified]
```

Do not implement `SevenZipBackend` during Phase 4 unless a concrete requirement proves it necessary.

---

# 2. Why libarchive Is the Initial Backend

Toss v0.1 currently requires approximately:

```text
Read / extract:
    ZIP
    7z
    RAR
    RAR5

Write:
    7z
```

A direct integration of selected 7-Zip source code could satisfy much of this.

However, Toss is expected to grow beyond those formats.

Potential future requirements include:

```text
.tar
.tar.gz
.tar.xz
.tar.zst
.tar.lz4

.gz
.xz
.zst
.lz4

.cab
.iso
.cpio
and other useful emergency formats
```

The long-term archive model therefore looks more like:

```text
Archive Format
      +
Compression / Filter
```

Examples:

```text
tar + gzip
tar + xz
tar + zstd
tar + lz4
```

rather than merely:

```text
ZIP
7z
RAR
```

libarchive is designed around this broader archive/filter model and is therefore a better initial foundation for Toss's expected expansion.

This does **not** mean every format supported by libarchive should be enabled immediately.

---

# 3. Do Not Enable Everything

The fact that libarchive supports many formats does not mean Toss should ship all of them.

The project remains governed by the binary-size and dependency-budget rules.

v0.1 should enable only the functionality required by the current milestone.

Conceptually:

```text
v0.1

Read:
    ZIP
    7z
    RAR/RAR5

Write:
    7z
```

Future versions may intentionally add:

```text
tar
gzip
xz
zstd
lz4
cab
iso
...
```

only when they provide useful emergency functionality.

Do not enable formats merely because they are available.

Every newly enabled format or filter must still pass the Toss feature-admission test.

---

# 4. Archive Architecture Must Be Backend-Agnostic

Do NOT expose libarchive concepts outside the libarchive backend.

The following must never become public archive-domain types:

```text
archive*
archive_entry*
ARCHIVE_OK
ARCHIVE_EOF
ARCHIVE_WARN
libarchive-specific format constants
libarchive-specific filter constants
```

These belong inside:

```text
backend/archive/libarchive/
```

or the equivalent implementation directory.

The rest of Toss must use Toss-owned domain types.

Desired dependency direction:

```text
ArchiveHandler
      ↓
ArchiveRouter
      ↓
ArchiveBackend trait
      ↓
Toss archive domain types
      ↓
backend implementation
      ↓
libarchive FFI
```

Never:

```text
ArchiveHandler
      ↓
libarchive FFI
```

---

# 5. Do Not Design the Trait Around Today's Formats

Forbidden design:

```rust
trait ArchiveBackend {
    fn extract_zip(...);
    fn extract_7z(...);
    fn extract_rar(...);
}
```

This hard-codes today's format list into the architecture.

Adding:

```text
tar.zst
lz4
cab
iso
```

would then require repeatedly expanding the backend interface.

Instead, model operations.

Conceptually:

```rust
trait ArchiveBackend {
    fn capabilities(&self) -> ArchiveCapabilities;

    fn probe(
        &self,
        input: &ArchiveInput,
    ) -> Result<ArchiveProbe>;

    fn list(
        &self,
        request: &ListRequest,
    ) -> Result<Vec<ArchiveEntry>>;

    fn extract(
        &self,
        request: &ExtractRequest,
    ) -> Result<ExtractResult>;

    fn create(
        &self,
        request: &CreateRequest,
    ) -> Result<CreateResult>;
}
```

The exact Rust API may evolve during implementation.

The architectural rule is more important than the exact signatures:

> Backends implement generic archive operations, not format-specific methods.

---

# 6. Separate Archive Format From Compression Method

Do not assume that:

```text
extension == compression algorithm
```

These are different concepts.

For example:

```text
foo.tar.zst
```

contains approximately:

```text
Archive format:
    TAR

Compression/filter:
    Zstandard
```

Similarly:

```text
foo.tar.gz

Archive:
    TAR

Compression:
    gzip
```

Domain types should therefore permit distinctions such as:

```rust
enum ArchiveFormat {
    SevenZip,
    Zip,
    Tar,
    Rar,
    Cpio,
    Cab,
    Iso,
    Unknown,
}
```

and:

```rust
enum CompressionMethod {
    Store,
    Deflate,
    Lzma,
    Lzma2,
    Bzip2,
    Xz,
    Zstd,
    Lz4,
    Unknown,
}
```

These enums are illustrative rather than frozen API.

Do not add every possible variant before it is needed.

The important architectural requirement is:

> Archive container and compression/filter are separate concepts.

---

# 7. Capability-Driven Backend Selection

Backends must eventually be selected by capability rather than hard-coded library identity.

Do not build logic such as:

```rust
if extension == "7z" {
    use_libarchive();
}
```

or:

```rust
if extension == "rar" {
    use_sevenzip();
}
```

Instead, the backend should be able to describe what it can do.

Conceptually:

```rust
struct ArchiveCapabilities {
    // supported read formats
    // supported write formats
    // supported compression/filter methods
    // encryption support
    // multi-volume support
    // streaming support
    // listing support
}
```

A more structured model may be used if it remains simple.

The important idea is:

```text
Requested operation
        +
Detected format
        +
Required features
        ↓
Capability matching
        ↓
Suitable backend
```

Example:

```text
Input:
    foo.7z

Operation:
    Extract

Required:
    SevenZip read

Available:
    LibarchiveBackend = yes

Result:
    use LibarchiveBackend
```

Future example:

```text
Input:
    foo.7z.001

Operation:
    Extract

Required:
    SevenZip read
    Multi-volume read

Available:
    LibarchiveBackend = insufficient
    SevenZipBackend    = supported

Result:
    use SevenZipBackend
```

This is the intended long-term model.

---

# 8. Do Not Overengineer the Router in v0.1

Although the architecture must allow multiple backends, v0.1 will initially have only one:

```text
LibarchiveBackend
```

Therefore do not create an elaborate plugin framework.

A simple router is sufficient.

For example:

```text
ArchiveRouter
    ↓
Vec<Box<dyn ArchiveBackend>>
```

or an even simpler static arrangement may be appropriate.

Do not create:

```text
DynamicArchiveBackendPluginRegistryFactory
```

Do not add runtime plugin loading.

Do not add shared-library discovery.

Do not add configuration files for backend priorities.

The architecture needs an extension point, not an extension framework.

---

# 9. Future Multi-Volume Support

Multi-volume archives are an important possible future requirement.

Examples include:

```text
archive.7z.001
archive.7z.002
archive.7z.003
```

and RAR families such as:

```text
archive.part1.rar
archive.part2.rar
archive.part3.rar
```

or other historical naming schemes.

Potential future creation:

```text
toss pack folder --volume 4G
```

However:

> Multi-volume support is NOT required for Phase 4 unless explicitly added to the milestone.

Do not prematurely introduce another archive engine solely because multi-volume support may be needed later.

Instead, ensure the domain model can represent it.

Potential concepts:

```rust
struct ArchiveInput {
    primary_path: PathBuf,
    volumes: Vec<PathBuf>,
}
```

or:

```rust
enum ArchiveInput {
    Single(PathBuf),
    MultiVolume {
        primary: PathBuf,
        volumes: Vec<PathBuf>,
    },
}
```

Exact representation is not fixed.

Do not implement speculative volume discovery complexity before required.

The architecture must simply avoid assuming forever that:

```text
one archive == one physical file
```

---

# 10. Future Specialized Backend

If a future requirement exposes a real libarchive limitation, Toss may add a specialized backend.

The most likely candidate is a backend based on selected 7-Zip source code.

Possible reasons include:

```text
better multi-volume behavior
specific 7z features
specific RAR behavior
advanced 7z creation options
performance
compatibility
```

But this backend must only be introduced after a concrete requirement and measurement justify it.

Future conceptual architecture:

```text
                   ArchiveHandler
                         │
                   ArchiveRouter
                         │
             capability matching
                         │
          ┌──────────────┴──────────────┐
          ↓                             ↓
 LibarchiveBackend              SevenZipBackend
          │                             │
 broad archive/filter             specialized
 compatibility                    capabilities
```

The presence of multiple backends must remain invisible to ordinary users.

Users interact with:

```text
toss archive.7z
```

not:

```text
toss --archive-engine=libarchive archive.7z
```

Backend selection is an implementation detail unless explicit diagnostics are requested.

---

# 11. If SevenZipBackend Is Ever Added

Do not directly expose 7-Zip C++ APIs to Rust.

Forbidden architecture:

```text
Rust
 ↓
direct C++ class bindings
 ↓
7-Zip internal interfaces everywhere
```

Preferred:

```text
Rust
 ↓
safe Rust wrapper
 ↓
small Toss-owned C ABI
 ↓
C++ adapter
 ↓
7-Zip source
```

Example conceptual C ABI:

```c
toss_archive_open(...);
toss_archive_close(...);

toss_archive_probe(...);
toss_archive_list(...);

toss_archive_extract(...);
toss_archive_extract_all(...);

toss_archive_create(...);
```

The C ABI should expose Toss concepts rather than 7-Zip implementation concepts wherever practical.

Do not expose:

```text
IInArchive
IOutArchive
IUnknown
PROPVARIANT
CMyComPtr
```

to Rust.

If 7-Zip source is vendored:

> Prefer keeping upstream source unchanged.

Do not copy random `.cpp` files into Toss and modify them until their origin becomes unclear.

Prefer:

```text
third_party/
└── 7zip/
    └── upstream source

native/
└── archive/
    └── sevenzip_adapter.cpp
```

Build only the required upstream translation units.

Keep Toss modifications in the adapter whenever possible.

---

# 12. Zstandard Support

Zstandard is a likely future feature.

Potential inputs include:

```text
file.zst
archive.tar.zst
```

Potential output:

```text
toss pack folder --format tar --compression zstd
```

Do not implement Zstd in Phase 4 unless required.

When added, model it as a compression/filter capability rather than creating an entirely separate Toss subsystem.

Conceptually:

```text
foo.tar.zst
     │
     ├── ArchiveFormat::Tar
     └── CompressionMethod::Zstd
```

A raw `.zst` stream may represent a compressed single stream rather than a multi-entry archive.

The Toss domain model should permit this distinction.

Do not assume every compressed file contains an archive directory structure.

---

# 13. LZ4 Support

LZ4 follows the same architectural principle.

Potential examples:

```text
file.lz4
archive.tar.lz4
```

Treat LZ4 as a compression/filter capability where appropriate.

Do not add a separate top-level `Lz4Handler` merely because the extension is `.lz4` unless future requirements prove that abstraction necessary.

Prefer:

```text
File detection
      ↓
Archive/compression subsystem
      ↓
CompressionMethod::Lz4
```

---

# 14. Single-Stream Compression vs Archive Containers

Toss must distinguish:

```text
Archive container
```

from:

```text
Compressed stream
```

For example:

```text
foo.zip
```

may contain many files.

But:

```text
foo.txt.zst
```

may simply mean:

```text
foo.txt
    ↓
Zstd stream
```

Therefore future automatic behavior may differ.

Conceptually:

```text
foo.tar.zst
→ decompress filter
→ read TAR
→ extract entries
```

while:

```text
foo.txt.zst
→ decompress
→ foo.txt
```

Do not force both through an artificial "archive entries" model if the backend/domain model can represent them more accurately.

---

# 15. File Detection Must Not Depend Only on Extension

The Toss-wide rule remains:

```text
extension
    ↓
content/magic detection when needed
    ↓
backend probe when useful
```

Archive detection may use:

```text
filename
extension
multi-extension
magic bytes
backend probing
```

Examples:

```text
foo.tar.zst
```

must not be reduced merely to:

```text
extension = .zst
```

The detector should eventually understand meaningful compound extensions.

Likewise:

```text
archive.7z.001
```

may require recognizing a volume naming pattern.

Do not implement every pattern in Phase 4.

Design detection so these additions remain possible.

---

# 16. Archive Security Is Toss-Owned Policy

Using libarchive does not transfer security responsibility away from Toss.

Toss must enforce its own extraction policy.

Archive entries are untrusted input.

At minimum protect against:

```text
../
../../
absolute paths
drive-prefixed paths
UNC escape paths
path normalization tricks
```

The final extraction destination for every entry must remain inside the selected output root.

Conceptually:

```text
output_root
    +
entry_path
    ↓
normalize / validate
    ↓
must remain within output_root
```

If it escapes:

```text
reject entry
```

Do not trust the archive filename.

Do not assume the backend handles every Toss security requirement automatically.

---

# 17. Symlink and Link Safety

Archive entries may represent:

```text
symbolic links
hard links
special files
```

These can create extraction-path security problems even if the entry pathname itself appears safe.

Before enabling restoration of such entries, define explicit policy.

For early Toss versions, conservative behavior is preferred.

Do not allow an archive to create a symlink outside the extraction root and then write subsequent entries through that symlink.

Security policy must consider both:

```text
lexical path traversal
```

and:

```text
filesystem traversal through links
```

Do not silently weaken this rule for compatibility.

The archive backends open the selected source or empty extraction staging
directory once. They resolve child names relative to an open directory, using
`openat` on Unix and `NtCreateFile` with a root directory handle on Windows.
Directory enumeration uses the same open directory. The filesystem layer
opens each descendant without following a symbolic link or reparse point.
Extraction creates each file exclusively and can reuse the open parent for
adjacent members. If an open directory is moved, its handle still identifies
that directory. The caller owns the staging directory and final publication.

The solid 7z writer keeps one parent directory handle during sequential
reads. Consecutive members in that directory use the pinned handle. Changing
parents resolves the next directory from the root again. Every opened file
still undergoes the regular-file, reparse and length checks.

Header-only listing retains at most 100,000 entries and 16 MiB of encoded
member names before printing, with no extraction. The extraction preflight
checks a 60-second time budget between members and reports an incomplete
estimate through the normal disk-risk prompt. This cannot interrupt an
individual libarchive call. The extraction pass checks declared
sizes again before creating each regular file, including members beyond a
partial preflight. It also counts actual bytes before each write.
[Windows native file open API](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntcreatefile)

For gzip and XZ TAR, skipping file bodies also decodes them. Before opening
the decompression callback, preflight asks whether the volume can cover the
largest estimate admitted by the configured limits. For allocation unit
`U > 0`, the estimate is `total_bytes + entries × (U − 1) + entries × U + reserve`.
It treats every possible entry as a regular file. This is an upper bound
on the estimate only. Implicit directories and concurrent writers can still
consume additional space.

If that estimate fits, the backend returns `None` and the staging pass checks
each declaration, actual byte count and compression trailer. Errors discard
the staging directory. On arithmetic overflow, unavailable disk information
or a smaller volume, the backend scans headers and the handler queries free
space again. The normal confirmation rules apply to the measured estimate.
Other formats always take the header scan path.

Explicit `test` reads every member through the extraction decoder in one
pass. It charges the default declared and actual byte limits, discards each
chunk and waits for the final header and any compressed TAR trailer before
reporting success. It never resolves member names against a destination.
Integrity coverage depends on the format and decoder. Plain TAR provides
no per-file payload checksum. Encrypted entries and sparse TAR are refused.

---

# 18. Archive Bomb / Resource Protection

The architecture should permit resource limits involving:

```text
entry count
compressed size
uncompressed size
compression ratio
individual entry size
total extracted size
nesting where relevant
```

Potential future policy:

```text
maximum file count
maximum total output
suspicious compression ratio warning
```

Do not necessarily implement every limit in Phase 4.

But do not design extraction APIs that make such limits impossible to enforce later.

Prefer streaming metadata and extraction callbacks/state that allow Toss to observe progress and totals.

---

# 19. Password / Encryption Future Support

Encrypted archives are likely to matter eventually.

Do not make v0.1 depend on implementing every encryption scheme.

But the API should not assume:

```text
archives never require credentials
```

Potential future request structure:

```rust
struct ExtractRequest {
    // ...
    password: Option<SecretString>,
}
```

The exact secret type is not prescribed here.

Do not log passwords.

Do not include passwords in normal diagnostics.

Do not store them in configuration by default.

Do not implement speculative credential management during Phase 4.

---

# 20. Streaming and Progress

Future Toss operations may need:

```text
progress display
cancellation
resource limits
streaming
```

Do not design backend APIs that require Toss to load an entire archive or file into RAM before processing.

Archive extraction should remain fundamentally stream-oriented.

Future progress may expose:

```text
entries completed
entries total
bytes processed
bytes total when known
current filename
```

v0.1 may use a simple CLI progress model.

Do not add a GUI solely for archive progress.

---

# 21. Output Naming

Default extraction remains predictable.

Example:

```text
D:\Downloads\foo.7z
```

should normally produce:

```text
D:\Downloads\foo\
```

Compound extensions require sensible future handling.

Examples:

```text
foo.tar.gz
→ foo/

foo.tar.zst
→ foo/
```

A single compressed stream may behave differently:

```text
foo.txt.zst
→ foo.txt
```

Exact naming rules should be covered by tests.

Never silently extract into an unrelated directory.

---

# 22. Existing Destination Policy

Never silently destroy existing output.

If:

```text
foo.7z
```

maps to:

```text
foo/
```

and `foo/` already exists, automatic mode must behave conservatively.

Future explicit policies may include:

```text
--overwrite
--skip
--rename
```

Do not invent implicit overwrite semantics.

---

# 23. Error Model

Backend-specific errors must be translated into Toss-owned archive errors.

Do not leak raw libarchive integer codes through high-level APIs.

Conceptually:

```rust
enum ArchiveError {
    UnsupportedFormat,
    CorruptArchive,
    PasswordRequired,
    InvalidPassword,
    UnsafePath,
    OutputConflict,
    PermissionDenied,
    ResourceLimitExceeded,
    BackendFailure,
}
```

This enum is illustrative.

Do not add speculative variants without need.

When preserving backend diagnostic text is useful, retain it as error context.

The user-facing error should remain understandable.

---

# 24. Unsafe / FFI Boundary

libarchive is a C library.

Raw FFI belongs in a narrow module.

Preferred layering:

```text
libarchive raw bindings
        ↓
LibarchiveHandle / safe wrappers
        ↓
LibarchiveBackend
        ↓
ArchiveBackend
```

High-level code must not manipulate:

```text
*mut archive
*mut archive_entry
raw C strings
raw ownership
```

directly.

All significant unsafe blocks must document:

```text
ownership
lifetime
nullability
buffer validity
cleanup
thread assumptions where relevant
```

RAII wrappers should release native resources reliably on both success and error paths.

---

# 25. Vendoring and Reproducibility

The intended release is a genuine single binary.

Do not require users to install:

```text
libarchive.dll
7z.exe
unrar.exe
tar
system package dependencies
```

for ordinary archive functionality.

Release builds should use a reproducible strategy suitable for static integration.

If libarchive is vendored:

```text
third_party/libarchive/
```

or another clearly defined dependency mechanism should identify the upstream version.

Do not silently depend on whichever system libarchive happens to exist on the build machine for official release artifacts.

Developer builds may optionally support system libraries if useful, but official release behavior must remain controlled and reproducible.

---

# 26. Dependency Closure Must Be Measured

libarchive itself may rely on compression libraries depending on enabled features.

Do not assume:

```text
"libarchive is one dependency"
```

The real cost is:

```text
libarchive
+
required compression/filter dependencies
+
runtime support
+
linker consequences
```

During implementation, record:

```text
enabled formats
enabled filters
native dependencies
final binary size
```

Do not guess binary size.

Measure release artifacts.

If enabling one feature unexpectedly adds substantial binary weight, report it before casually accepting the increase.

---

# 27. Binary-Size Baseline

Before integrating the archive backend, record the release binary size.

Example:

```text
Baseline toss.exe:
    X bytes
```

After minimal archive integration:

```text
Archive-enabled toss.exe:
    Y bytes

Delta:
    Y - X
```

When future formats are enabled, record deltas where practical.

Example:

```text
+ Zstd:
    +N bytes

+ LZ4:
    +M bytes
```

These numbers must come from actual release builds.

Do not invent estimates and present them as measurements.

---

# 28. Performance Must Be Measured, Not Assumed

Do not choose or reject an archive backend based solely on claims such as:

```text
"7-Zip must be faster"
```

or:

```text
"libarchive must be lighter"
```

When performance becomes relevant, benchmark representative files.

Potential corpus:

```text
many tiny files
few large files
highly compressible data
already-compressed media
Unicode filenames
deep directory trees
large archives
```

Correctness and security remain more important than benchmark wins.

---

# 29. Test Corpus Requirements

Phase 4 must introduce archive corpus tests.

Minimum categories:

```text
tests/corpus/archive/
├── valid/
├── corrupt/
├── unicode/
├── security/
└── edge/
```

Examples should include, where legally distributable and practical:

```text
simple.zip
simple.7z
simple.rar
simple-rar5.rar

empty archive
zero-byte member
Unicode filenames
spaces
deep directories
duplicate filenames

truncated archive
invalid header
corrupt member

../ traversal attempt
absolute path attempt
link-related escape case
```

Future additions:

```text
multi-volume/
zstd/
lz4/
encrypted/
large/
```

Every fixed archive bug should become a regression test whenever practical.

---

# 30. Round-Trip Tests

For formats Toss writes, test:

```text
source directory
      ↓
Toss create
      ↓
archive
      ↓
Toss extract
      ↓
compare
```

Comparison should verify appropriate properties such as:

```text
file contents
relative paths
empty directories where supported
Unicode names
```

Do not require preservation of metadata Toss does not claim to preserve.

---

# 31. Cross-Backend Tests

If a second backend is ever added, shared behavior must be tested against the same abstract test suite where practical.

Example:

```text
ArchiveBackend conformance tests
        │
        ├── LibarchiveBackend
        └── SevenZipBackend
```

This prevents backend-specific semantics from leaking upward.

Do not create completely independent behavior definitions for each backend.

---

# 32. Feature Flags

Archive support must remain feature-gated according to the main Toss architecture.

Conceptually:

```toml
[features]
archive = []
```

Large optional filters/codecs may later receive narrower feature gates if measurements justify them.

Possible future concept:

```text
archive
archive-zstd
archive-lz4
archive-multivolume
```

Do not create these flags prematurely.

A feature flag is justified when it meaningfully controls:

```text
binary size
native dependencies
platform support
security surface
```

not merely because every format could theoretically have its own switch.

---

# 33. Native vs Portable Builds

The archive abstraction must work in both Toss build families.

Do not assume:

```text
Windows Native == libarchive
Portable == something else
```

Backend selection and build composition are separate decisions.

For v0.1, using libarchive across builds may be the simplest and most reliable choice.

A future native build may choose a different backend only if measurements show a meaningful advantage.

Do not duplicate archive implementations solely for architectural symmetry.

---

# 34. Windows Shell Is Not the Primary Archive Backend

Windows provides some native ZIP-related functionality.

That does not make it an adequate Toss archive engine for the current requirements.

Toss requires at least:

```text
ZIP
7z
RAR/RAR5
7z creation
```

Therefore do not create a Windows-only ZIP backend merely to satisfy the "OS capability first" rule.

That rule is subordinate to:

```text
reliability
consistent behavior
reasonable architecture
actual feature requirements
```

OS-native functionality should be used when it genuinely improves Toss, not mechanically.

---

# 35. External Programs Are Not an Archive Backend

Official Toss releases must not implement archive functionality by invoking:

```text
7z.exe
unrar.exe
tar
powershell archive commands
system-installed utilities
```

The emergency-tool premise requires Toss to work when those tools are absent.

External programs may be useful during development or compatibility testing, but not as required runtime dependencies.

---

# 36. Do Not Reimplement Compression Algorithms

Toss-owned code must not implement:

```text
Deflate
LZMA
LZMA2
Zstandard
LZ4
RAR codecs
```

merely to reduce dependencies or remain "pure Rust."

Use mature implementations.

Toss's value is:

```text
detection
dispatch
safe defaults
integration
portable emergency behavior
```

not inventing new codec implementations.

---

# 37. Do Not Add Formats Without a Use Case

libarchive supporting a format is not sufficient reason to expose it through Toss.

Before adding a format, ask:

```text
Is this a plausible emergency file-handling need?

Does Toss provide meaningful value when the specialized tool is missing?

Is the default action obvious and safe?

What dependency/binary-size cost does it introduce?

Can we test it reliably?
```

Only then add it.

---

# 38. Archive CLI Direction

Automatic mode remains primary:

```text
toss archive.7z
→ extract
```

Explicit mode:

```text
toss extract archive.7z
```

Creation:

```text
toss pack folder/
```

Future explicit options may include:

```text
toss pack folder --format 7z
toss pack folder --format tar --compression zstd
toss pack folder --volume 4G

toss extract archive --output path
toss list archive
```

Do not implement all future syntax during Phase 4.

CLI design should merely avoid blocking these future forms.

---

# 39. Automatic Behavior for Future Formats

Possible future defaults:

```text
archive.zip
→ extract

archive.7z
→ extract

archive.rar
→ extract

archive.tar.zst
→ extract

file.txt.zst
→ decompress to file.txt

folder/
→ create default archive
```

These are architectural examples, not an instruction to implement them now.

Default behavior must always satisfy the Toss safe-default rule.

---

# 40. Multi-Extension Detection

Future detector logic should permit:

```text
.tar.gz
.tar.xz
.tar.zst
.tar.lz4
.7z.001
.part1.rar
```

Do not implement extension matching as only:

```rust
Path::extension()
```

followed by a permanent single-extension switch.

It is acceptable for v0.1 to use simple extension detection internally if the detector abstraction can later evolve.

The architecture must not make compound extension support invasive.

---

# 41. Probe vs Trust

A file extension selects an initial expectation.

The backend may then probe the actual input.

Example:

```text
foo.zip
    ↓
expected ZIP
    ↓
probe
    ↓
actual archive differs
```

Toss should prefer truthful detection over blindly trusting the suffix.

However, automatic fallback behavior must remain conservative.

Do not reinterpret arbitrary unknown data as an archive and perform extraction merely because a weak heuristic matched.

---

# 42. Backend Failure and Fallback

If multiple backends exist in the future:

```text
Backend A says:
    unsupported capability
```

may allow routing to:

```text
Backend B
```

But:

```text
Backend A says:
    archive is corrupt
```

must not automatically mean:

```text
try every backend until one accepts it
```

Blind fallback can create inconsistent or unsafe behavior.

Differentiate:

```text
Unsupported
```

from:

```text
Recognized but invalid/corrupt
```

and:

```text
Backend internal failure
```

Routing policy must use that distinction.

---

# 43. Backend Priority

If multiple backends can satisfy the same operation, priority should be deterministic.

Conceptually:

```text
1. backend known to provide required capability reliably
2. backend preferred by build/profile policy
3. fallback backend
```

Do not make backend order depend accidentally on:

```text
filesystem enumeration
hash-map iteration
link order
```

If multiple backends are eventually present, document the priority policy.

---

# 44. Do Not Expose Backend Choice as Normal UX

Users should think in terms of files and operations.

Good:

```text
toss archive.7z
toss extract archive.7z
```

Avoid normal UX such as:

```text
toss --backend=libarchive
toss --backend=7zip
```

A backend override may eventually exist as a hidden/debug/developer option if useful for testing.

It should not become part of ordinary usage unless a real user-facing reason emerges.

---

# 45. Phase 4 Implementation Sequence

Agents implementing Phase 4 should proceed in this order.

## Step 1 — Domain Model

Create the minimum Toss-owned types needed for:

```text
ArchiveInput
ArchiveEntry
ArchiveProbe
ExtractRequest
ExtractResult
ArchiveError
```

Do not model every future feature.

Only preserve the extension points described by this document.

---

## Step 2 — ArchiveBackend Interface

Define the smallest useful backend abstraction.

It should support at least the operations required by Phase 4.

Do not expose libarchive types.

Do not add format-specific methods.

---

## Step 3 — Raw libarchive Integration

Add the raw/native binding layer.

Keep it isolated.

Verify:

```text
build
link
cleanup
basic open/close
```

before building high-level functionality.

---

## Step 4 — Safe Wrapper

Wrap native ownership and lifetime.

No raw archive handles should escape into handler code.

Test cleanup on both success and failure.

---

## Step 5 — Probe / List

Implement archive opening and basic entry enumeration before extraction.

This provides a safer debugging surface.

Verify:

```text
ZIP
7z
RAR/RAR5
Unicode entry names
corrupt input
```

---

## Step 6 — Safe Extraction

Implement extraction with Toss-owned path policy.

Do not simply ask the backend to extract everything directly to arbitrary disk paths without Toss validation.

Validate each destination.

Add traversal regression tests immediately.

---

## Step 7 — Automatic Dispatch

Connect:

```text
toss archive.zip
toss archive.7z
toss archive.rar
```

to:

```text
ArchiveHandler
```

and then the backend.

Do not add unrelated archive features.

---

## Step 8 — Binary Measurement

Record:

```text
pre-archive release size
post-archive release size
```

Report native dependency closure.

Do not guess.

---

## Step 9 — Integration Corpus

Run:

```text
valid
corrupt
Unicode
security
```

tests.

Fix regressions before expanding scope.

---

## Step 10 — Phase 4 Completion Report

The agent must report:

```text
formats actually enabled
operations actually supported
native dependencies
binary-size delta
tests executed
security cases covered
known limitations
future capability gaps
```

Do not claim unsupported future functionality.

---

# 46. Phase 5 Interaction

Phase 5 introduces:

```text
directory
    ↓
7z archive creation
```

Reuse the same archive abstraction.

Do not create a separate:

```text
CompressionBackend
```

solely for directory-to-7z if the ArchiveBackend naturally owns archive creation.

Conceptually:

```text
DirectoryHandler
      ↓
CreateRequest
      ↓
ArchiveRouter
      ↓
LibarchiveBackend
```

This keeps extraction and creation under one coherent archive domain.

---

# 47. Future Zstd/LZ4 Phase

When Zstd or LZ4 is requested:

1. Confirm the actual user-facing use case.
2. Determine whether it is:
   - raw stream compression/decompression;
   - archive filter;
   - 7z compression method;
   - some combination.
3. Determine backend support.
4. Enable only required functionality.
5. Measure binary-size delta.
6. Add corpus files.
7. Add detection tests.
8. Add round-trip tests if Toss writes the format.
9. Document CLI/default behavior.
10. Do not redesign ArchiveHandler unless the existing abstraction genuinely cannot express the requirement.

---

# 48. Future Multi-Volume Phase

When multi-volume support becomes a real milestone:

1. Define exact required families:

```text
7z volumes?
RAR volumes?
ZIP split archives?
creation?
extraction only?
```

2. Build a legal test corpus.

3. Test LibarchiveBackend first.

4. Record exact unsupported or unreliable behavior.

5. Only then evaluate another backend.

6. If another backend is needed, implement it behind `ArchiveBackend`.

7. Add capability flags describing volume behavior.

8. Add deterministic routing.

9. Run the same security/path policy regardless of backend.

10. Measure binary-size impact before merging.

Do not add a second archive engine merely because it might theoretically be useful someday.

---

# 49. Criteria for Adding SevenZipBackend

A SevenZipBackend is justified only if at least one important requirement satisfies something like:

```text
LibarchiveBackend:
    unsupported
    or materially unreliable
    or materially incompatible
```

and:

```text
SevenZipBackend:
    demonstrably solves the requirement
```

Possible examples:

```text
required multi-volume behavior
specific 7z functionality
important archive compatibility
meaningful size/performance advantage
```

Before merging, compare:

```text
binary-size delta
build complexity
FFI LOC
unsafe surface
test results
format compatibility
maintenance cost
```

Do not select it based on brand preference.

---

# 50. No Backend Loyalty

Neither libarchive nor 7-Zip is part of Toss's identity.

Toss's identity is:

> Give Toss a file; Toss safely performs the useful operation.

Therefore:

```text
libarchive
7-Zip
Rust crates
OS APIs
```

are implementation tools.

Do not distort the public architecture to match one library's worldview.

Toss owns the domain model.

Backends adapt to Toss.

Toss does not adapt its entire architecture to a backend.

---

# 51. Decision Summary

Current decision:

```text
Phase 4:
    libarchive

Why:
    broad archive/filter model
    ZIP / 7z / RAR-family coverage
    future Zstd/LZ4/tar-style expansion
    mature C API
    cross-platform suitability
```

Current architecture:

```text
                    Toss
                     │
               ArchiveHandler
                     │
                ArchiveRouter
                     │
              ArchiveBackend
                     │
            LibarchiveBackend
                     │
                 libarchive
```

Future architecture if required:

```text
                    Toss
                     │
               ArchiveHandler
                     │
                ArchiveRouter
                     │
             capability matching
                     │
          ┌──────────┴───────────┐
          ↓                      ↓
 LibarchiveBackend       SpecializedBackend
                               │
                        possibly 7-Zip
```

Future formats such as:

```text
Zstd
LZ4
tar.zst
tar.lz4
```

should fit naturally into the archive/filter model.

Future multi-volume support should fit naturally into:

```text
ArchiveInput
+
ArchiveCapabilities
+
ArchiveRouter
```

without requiring Toss Core to know which library implements it.

---

# 52. Agent Hard Constraints

An agent working on the archive subsystem MUST NOT:

```text
- invoke external 7z.exe/unrar/tar as required runtime behavior;
- reimplement compression algorithms;
- expose libarchive types outside its backend;
- hard-code ArchiveBackend around ZIP/7z/RAR method names;
- assume one archive always equals one physical file forever;
- assume extension alone is authoritative;
- silently overwrite existing output;
- trust archive entry paths;
- allow path traversal;
- leak raw native handles into handlers;
- scatter unsafe FFI throughout the project;
- enable every libarchive format merely because it exists;
- add a second archive backend speculatively;
- add multi-volume support before it is a milestone;
- add Zstd/LZ4 before their use case is defined;
- guess binary-size impact;
- claim tests that were not run;
- perform unrelated refactors while implementing archive support;
- weaken the single-binary release requirement for convenience.
```

An agent MUST:

```text
- preserve backend independence;
- preserve future capability-based routing;
- keep native code behind a narrow boundary;
- use Toss-owned domain types;
- enforce Toss-owned extraction safety policy;
- test Unicode paths;
- test corrupt archives;
- test traversal attacks;
- record binary-size impact;
- document native dependency closure;
- convert fixed bugs into regression tests where practical;
- report known limitations honestly.
```

---

# 53. Final Architectural Principle

The archive subsystem must remain understandable as:

```text
                What operation is requested?
                           │
                           ↓
                 What kind of input is this?
                           │
                           ↓
                What capabilities are needed?
                           │
                           ↓
             Which compiled backend can do it?
                           │
                           ↓
                Apply Toss safety policy
                           │
                           ↓
                       Execute
```

Not:

```text
extension
   ↓
call some library
```

And not:

```text
Toss == libarchive
```

or:

```text
Toss == 7-Zip
```

The long-term invariant is:

> **Toss owns the behavior, safety rules, routing, and domain model. Libraries provide capabilities.**

This allows the archive subsystem to begin small with libarchive, expand naturally to Zstd/LZ4 and additional archive/filter formats, and add a specialized 7-Zip-based backend later if real multi-volume or compatibility requirements justify the additional complexity.

That flexibility must be preserved from Phase 4 onward without prematurely implementing features that Toss does not yet need.
````

---

# 54. Dependency Decision Record (Phase 4)

> Status: **Decided**
>
> Basis: measurement, not expectation. Every number below came from a
> `cargo build --release --features archive` on the primary development
> target, with the binaries inspected afterwards.

## 54.1 What was decided

```text
third_party/libarchive   3.8.9    BSD-3-Clause
third_party/zlib         1.3.1    zlib license
third_party/xz (liblzma) 5.6.4    0BSD (liblzma)

All three vendored verbatim, built and linked statically by build.rs,
enabled only for what the current milestone needs (§3, §37).
```

zlib and liblzma are not optional extras: without them libarchive compiles
but refuses to inflate, so ZIP Deflate entries and 7z LZMA entries cannot be
read at all. RAR/RAR5 needs neither.

## 54.2 The measurement ladder

Two passes were taken. The first registered every format libarchive knows
(`support_format_all`) and therefore overstated the cost; the second
registered only the four readers v0.1's milestone names (§18.1) and is the
figure that counts.

**Corrected — four readers only:**

| Stage | Configuration | `toss.exe` | Δ |
|---|---|---|---|
| baseline | no archive feature | 168,448 | — |
| A′ | libarchive + ZIP/7z/RAR/RAR5 readers, no codecs | 407,552 | +239,104 |
| B′ | + zlib 1.3.1 (Deflate) | 430,592 | **+23,040** |
| C′ | + liblzma 5.6.4 (LZMA/LZMA2) | **502,272** | **+71,680** |

**First pass — `support_format_all`, kept for comparison:**

| Stage | `toss.exe` | Δ |
|---|---|---|
| A | 558,080 | +389,632 |
| B | 586,240 | +28,160 |
| C | 660,480 | +74,240 |

Registering four readers instead of all of them saves **150,528 bytes** at
stage A and **158,208 bytes** at stage C. That gap is the measurable price
of enabling formats because they happen to exist (§3).

Total cost of the archive subsystem once wired up: **168,448 → 502,272
(+333,824 bytes, 0.48 MB)**.

## 54.3 Capability results (all five passed)

| Case | Result |
|---|---|
| ZIP, stored | `entries=2 bytes=23` |
| ZIP, Deflate | `entries=2 bytes=231` |
| 7z, LZMA1 | `entries=1 bytes=27328` |
| 7z, LZMA2 | `entries=1 bytes=27328` |
| RAR5, compressed | `entries=1 bytes=1200` |

Samples came from libarchive's own uu-encoded test corpus, decoded into a
scratch directory for the measurement and not committed.

**RAR/RAR5 requires no extra compression dependency**, verified two ways:
it decoded at stage A′ with no zlib and no liblzma present, and
`archive_read_support_format_rar5.c` guards its `zlib.h` include with
`#ifdef HAVE_ZLIB_H`, falling back to a bundled `archive_crc32.h`.

## 54.4 Single executable and dependency closure

The import table of the final binary lists exactly what the baseline
listed — `KERNEL32.dll`, `ntdll.dll`, `VCRUNTIME140.dll`. **No `zlib.dll`,
no `lzma.dll`, no `archive.dll`**, so the spike added no runtime dependency
(§44). The three are statically linked; `build.rs` names `zlibstatic` and
`lzma` explicitly so no import library can be picked up by accident.

Vendored tree sizes, measured:

| | Extracted | Files |
|---|---|---|
| libarchive 3.8.9 | 27,702,476 B (library alone 18,764,074 B) | 1,683 (library 1,023) |
| zlib 1.3.1 | 4,390,808 B | 253 |
| xz 5.6.4 | 9,410,885 B (liblzma 1,405,271 B) | 605 (liblzma 166) |

Tarball SHA-256 values and source URLs are recorded in
`third_party/UPSTREAM.md`.

## 54.5 7-Zip comparison — closed without implementation

Measured from the official `7z2603-src.tar.xz` (1,552,200 bytes):

| | 7-Zip 26.03 | libarchive 3.8.9 |
|---|---|---|
| Source tree | 10,146,430 B / 1,292 files (999 C/C++) | 27,702,476 B / 1,683 |
| License | **GNU LGPL v2.1+**; `Compress/Rar*` is LGPL **plus** the unRAR restriction | **BSD-3-Clause** |
| Build system | nmake makefiles, **no CMakeLists.txt** | CMake |
| Readers present | `ZipHandler.cpp`, `7zHandler.cpp`, `Rar5Handler.cpp` | yes |

The license difference is the substantive one: Toss ships as a statically
linked single executable, and 7-Zip's LGPL is copyleft while all three
adopted libraries are permissive. That contrast is a fact read from
`7z-src/DOC/License.txt`, not an opinion.

**Recorded as `unknown`, deliberately not estimated:**

- binary-size delta of a 7-Zip-based integration
- whether a minimal zip/7z/rar-only TU set builds under our CMake/MSVC flow
- effort and shape of the C++ → C ABI → FFI adapter §11 would require
- end-to-end capability equivalence

Producing those numbers would mean building a second backend, which is
exactly what was ruled out before the data existed. An unmeasured estimate
would be worse than `unknown`.

**No second backend is implemented, and no C++ adapter spike is to be
undertaken.** Re-evaluation is permitted only if libarchive demonstrates a
capability gap confirmed by a test — multi-volume or a concrete
compatibility failure, for instance — under the criteria in §49.

## 54.6 What this replaced

Before this record the reasoning was "libarchive seems like a reasonable
choice". It is now "libarchive plus the two codecs it needs adds 333,824
bytes and every target format decodes". For a project where §16 makes
binary size a first-class metric, the second sentence is the one that
justifies the decision.

---

# 55. Binary Size And Dependency Closure (Phase 4, step 8)

> Status: **Measured**
>
> All figures from `cargo build --release --locked` on the primary
> development target. No number here is estimated.

## 55.1 Size

| Build | `toss.exe` |
|---|---|
| pre-archive — without the `archive` feature | **186,880** |
| post-archive — `--all-features` | **529,920** |
| **delta** | **+343,040 bytes (+0.33 MB)** |

For continuity with earlier records, the size measured before any handler
existed was 168,448; the pre-archive figure grew to 186,880 as the CLI,
detection and info paths gained code, which is unrelated to archive support.

## 55.2 Native dependency closure

**Shipped as part of `toss.exe` — statically linked, no separate files:**

| Static library | Size at build time | Provides |
|---|---|---|
| `archive.lib` | 2,817,088 | libarchive 3.8.9 |
| `lzma.lib` | 578,218 | liblzma 5.6.4 (LZMA/LZMA2) |
| `zlibstatic.lib` | 201,108 | zlib 1.3.1 (Deflate) |

**Runtime imports of the shipped binary:**

```text
KERNEL32.dll
ntdll.dll
VCRUNTIME140.dll
```

**Identical to the pre-archive baseline.** No `zlib.dll`, no `lzma.dll`, no
`archive.dll`, no system libarchive. The MSVC runtimes were already a
dependency of any Rust MSVC binary and are not attributable to this work
(§44).

**Required to build, not to run:** CMake, a C compiler (MSVC on Windows, cc
on Linux), and no network access — the sources are vendored (§25).

## 55.3 What is not counted here

The `release` figure is measured with the archive subsystem present but
unused: nothing in the product yet routes an input through it in a way that
forces the linker to keep more than it needs. The first time a handler is
wired end to end the number will move again, and §27 asks for that to be
recorded when it does rather than smoothed over.

> §56.4 records the movement. The prediction was right about the movement
> and wrong about the trigger: extraction was already wired by the time step
> 8 measured, and the number that moved was Phase 5's.

---

# 56. Phase 4 Completion Report (step 10)

> Status: **Complete**
>
> Measured at commit `5167a13`, working tree clean, primary development
> target (Windows x64, MSVC). Every figure below was produced by running the
> command it names. Nothing here is estimated.

This historical report describes the Phase 4 baseline and the initial Phase 5
directory writer. For current formats, read-only commands and extraction
limits, see the [README](README.md) and the preflight notes above.

## 56.1 Formats enabled at the milestone

Read, registered **by name** in `Reader::register` — never
`archive_read_support_format_all`, because naming a format here means Toss has
admitted it (§3, §37):

```text
ZIP          archive_read_support_format_zip
7z           archive_read_support_format_7zip
RAR 4.x      archive_read_support_format_rar
RAR 5.x      archive_read_support_format_rar5
```

Write, advertised through `ArchiveCapabilities::write`:

```text
7z           archive_write_set_format_7zip
```

**No compression *filters* are registered.** ZIP, 7z and RAR carry their own
entropy coding inside the container, so none of them needs one. The
consequence is worth stating plainly rather than leaving to be discovered:
`.tar`, `.tar.gz`, `.tar.xz` and `.tar.bz2` are not readable, because neither
the tar container nor the gzip/xz/bzip2 filter was ever enabled (§15, §37).
They were not in §18.1's milestone and they are not in this report as support.

The capability router reports exactly what is above: `read = [Zip, SevenZip,
Rar]`, `write = [SevenZip]`. RAR 4.x and RAR 5.x are two libarchive readers
and one Toss format (§6).

## 56.2 Operations at the milestone

| Operation | Trait method | Product caller |
|---|---|---|
| Identify a container | `probe` | none yet — arrives with `toss info` (§4.2, §20) |
| List members | `list` | Backend only at the milestone. Current builds expose `toss list archive.zip`. |
| Extract into a chosen root | `extract` | `toss archive.7z`, `toss extract archive.7z` |
| Compress a directory | `create` | `toss folder/`, `toss pack folder/` |

End-to-end CLI behaviour, all verified by `tests/archive.rs` and
`tests/directory.rs` against the shipped binary:

```text
toss archive.zip   → archive/            beside the input   (§21)
toss extract a.7z  → a/                  same destination
toss folder/       → folder.7z           beside the input   (§26)
toss pack folder/  → folder.7z           same destination
```

`probe` and `list` are implemented, tested, and deliberately still behind
`backend::archive`'s scoped `allow(dead_code)`. That allowance's comment says
to delete entries as they gain callers and not to add to it; neither has
happened.

Not supported: no inspection or hash verb, no encryption, no multi-volume, no
second backend.

## 56.3 Native dependencies

**Unchanged since step 8**, and verifiably so: `git diff eba7886..HEAD --
build.rs third_party` is empty, so nothing that produces a native library has
been touched. §55.2 remains the record; summarised:

| | |
|---|---|
| `archive.lib` | libarchive **3.8.9** |
| `lzma.lib` | liblzma **5.6.4** |
| `zlibstatic.lib` | zlib **1.3.1** |
| Linkage | static, inside `toss.exe`, no separate files |
| Runtime imports | `KERNEL32.dll`, `ntdll.dll`, `VCRUNTIME140.dll` — identical to the pre-archive baseline |
| Build needs | CMake, a C compiler, **no network** — sources are vendored (§25) |

No `zlib.dll`, no `lzma.dll`, no `archive.dll`, no system libarchive.

## 56.4 Binary-size delta

`cargo build --release --locked`, measured, in bytes:

| Build | pre-archive (§55) | Phase 4 complete (§55) | **now** | Δ since §55 |
|---|---|---|---|---|
| `--all-features` | 186,880 | 529,920 | **664,064** | **+134,144** |
| no features | 186,880 | 186,880 | **189,952** | **+3,072** |

Phase 4's own delta, for continuity: **+343,040** (§55.1).

The +134,144 splits into two measured pieces:

```text
Phase 5 (commit 922de44)        +133,120   529,920 → 663,040
step 9 corpus + locale fix      +  1,024   663,040 → 664,064
```

The second figure is test-only changes plus moving the locale pin, and 1,024
bytes is consistent with code layout shifting rather than anything new being
compiled in. The first figure is Phase 5's: creating a 7z pulls libarchive's
7z writer and its LZMA encoder into a link that a read-only build never
referenced. **That attribution is reasoning, not a measurement** — the two
totals are measured, the composition between them is not, and §52 asks for
that distinction to be made rather than blurred.

Unintentional growth: none. Every byte above the §55 line is accounted for by
a shipped capability.

## 56.5 Tests executed

| | Windows | Linux |
|---|---|---|
| unit (`src/`) | 91 | 90 |
| `tests/archive.rs` (extraction, e2e) | 6 | 6 |
| `tests/directory.rs` (packing, e2e) | 3 | 3 |
| **total, `--all-features`** | **100** | **99** |
| total, no features | 75 | 74 |

The one-test difference is `a_windows_path_keeps_its_directory_and_strips_the_suffix`,
which is `#[cfg(windows)]` on purpose: a backslash is a separator on Windows
and an ordinary character on Unix, so asserting Windows path rules on Linux
would be asserting the wrong thing (§22).

Both integration targets are empty without the `archive` feature — each
starts with `#![cfg(feature = "archive")]`, because their subject is the
backend the feature compiles in.

Also run and passing:

```text
cargo fmt --check                              both platforms
cargo clippy --all-targets -- -D warnings      both platforms, with and without features
cargo test --all-features                      both platforms
LANG=C LC_ALL=C cargo test --all-features      Linux — see §56.7 item 9
```

Plain `cargo clippy` (no features) was **failing** before this step: `router()`
needs its `mut` only when a backend is compiled in. CI never saw it because CI
only runs `--all-features`. Fixed, and now part of what "clippy is green"
means.

**Corpus: 19 committed samples in 5 folders**, every one executed on every run
by a sweep that walks the directories rather than naming files, so a sample
added later is covered without anyone remembering to write a test for it (§29):

```text
valid/     4     simple.zip simple.7z simple-rar4.rar simple-rar5.rar
unicode/   2     utf8-paths.zip unicode-rar5.rar
edge/      5     empty zero-byte-member spaces-in-names deep-directories duplicate-names
corrupt/   4     malformed.zip malformed.7z truncated corrupt-member
security/  4     symlink traversal absolute-path drive-path
```

## 56.6 Security cases covered

| Case | How it is asserted |
|---|---|
| `../` traversal | policy unit tests (climbing out, drive, absolute, empty member); a `stored_zip` synthesised in the test; **and** committed `security/traversal.zip` through the real binary |
| absolute path | `security/absolute-path.zip` end-to-end, plus a check that the named target does not exist at the filesystem root |
| drive / UNC path | `security/drive-path.zip` end-to-end; policy unit tests for `Prefix` |
| symlink escape | `security/symlink.zip`: counted, never created (§17) |
| concurrent directory replacement | the filesystem test moves an open directory or its ancestor, creates a replacement and checks which directory receives writes |
| silent overwrite | extraction and packing both refuse with exit 1 and leave the first result byte-identical (§27) — unit and e2e |
| corrupt input | `malformed.zip`, `malformed.7z`, `truncated.zip`, `corrupt-member.zip` must all fail on full consumption; corrupt exits **6**, unsupported exits **3**, and the two must not collapse (§24, §42) |
| Unicode filenames | `utf8-paths.zip`, `unicode-rar5.rar`, plus a round trip that packs and re-extracts a directory whose name is Chinese and contains an emoji |
| untrusted parsers | `raw.rs` declarations carry their contract; `Reader`, `Writer` and `PendingEntry` are RAII, so a header write that fails halfway still frees what it allocated (§31) |
| output-location integrity | the sweep asserts two things of every hostile sample: a defined outcome **and** nothing written outside the output root — an archive that "succeeded" through `../` would satisfy a check on the return value alone |

Deliberately **not** covered yet, because nothing implements them:

- archive bombs: no maximum extracted size, no file-count limit, no
  compression-ratio warning (§18, and §29 of `Toss_AGENTS.md`);
- encrypted archives;
- fuzzing (Phase 9).

## 56.7 Known limitations

1. **No archive-bomb limits.** §18's four numbers — compressed size,
   uncompressed size, file count, ratio — are all available from libarchive and
   none of them is enforced or reported. The architecture does not preclude it;
   nothing does it.
2. **No encryption.** A password-protected archive fails as corrupt input
   rather than prompting (§19).
3. **No multi-volume** (§9).
4. **`probe` and `list` have no product caller.** They are complete and
   tested; their caller is `toss info`, which is v0.2 (§20).
5. **No compression filters**, so no `.tar`/`.tar.gz`/`.tar.xz`/`.tar.bz2`
   (§56.1). Not a regression — none were ever in scope — but it is the answer
   to "why doesn't this open my tarball".
6. **RAR is read-only.** libarchive cannot write RAR and Toss does not try
   (§36: do not reimplement compression).
7. **Extraction restores paths and bytes, not metadata.** Links, permissions,
   ownership and timestamps are not written back; what is left out is counted
   and reported rather than dropped in silence (§17). Round-trip tests compare
   contents, relative paths and empty directories — not metadata Toss does not
   claim to preserve (§30).
8. **Duplicate member names stop extraction.** The second one hits
   `create_new` and returns a conflict rather than overwriting (§22). Defined
   and safe; not friendly. `edge/duplicate-names.zip` is the fixture.
9. **A machine with no `C.UTF-8` is not diagnosed.** `pin_utf8_locale` ignores
   the result of `setlocale`; on such a machine a non-ASCII name would fail
   later with libarchive's conversion message, which names the file but not the
   cause. Verified that `LANG=C` *with* `C.UTF-8` available is fine — 99/99 —
   because the pin ignores `LANG` by design.
10. **Exit code 5 (permission denied) has no automated test.** The mapping
    exists and is table-tested at the enum level; no test makes a real
    permission failure occur.
11. **The Phase 5 size attribution in §56.4 is reasoned**, not measured
    separately.
12. **All 10 samples added in step 9 are ZIP.** `valid/` covers all four
    containers Toss reads; the edge, corrupt and hostile shapes were generated
    from scratch for this repository, and ZIP is the only one of the four whose
    fixtures this project can produce without shipping a third party's files.
    7z fixtures are now possible in principle, since `create` exists — see
    §56.8.

## 56.8 Future capability gaps

Not promises; candidates that must still pass §49's admission checklist.

| Gap | Where it is already written down |
|---|---|
| `toss info`, `toss hash` — gives `probe`/`list` their caller | `Toss_AGENTS.md` §20 (v0.2) |
| archive-bomb limits and ratio warnings | §18 here; `Toss_AGENTS.md` §29 |
| encrypted archives | §19 here |
| multi-volume | §9 here |
| Zstd / LZ4 | §47 here — only after the use case is defined |
| 7z (and other) edge/corrupt/hostile fixtures | §29 here; `create` now makes them producible |
| second backend | §49 here; **closed** at §54.5 |
| fuzz targets over detection, metadata, path resolution | `Toss_AGENTS.md` §34, Phase 9 |
| `aarch64-pc-windows-msvc` | `Toss_AGENTS.md` §36 |
| automated exit-code-5 test | §56.7 item 10 |

---

The subsystem is still understandable as one sentence: **give Toss an
archive, it extracts beside it without touching anything that is already
there; give it a directory, it packs beside it the same way.** Every number
above exists to say whether that sentence is true.

