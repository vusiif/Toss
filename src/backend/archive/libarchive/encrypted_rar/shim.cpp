// The C interface Toss uses for unrarun, matched by `raw.rs`.
//
// unrarun has a C interface of its own, but it decodes one member per call.
// In a solid archive each call would start again from the first member.
//
// No exception leaves this file, and no path is opened here: the archive is
// read, and the members are written, by callbacks into Rust.

#include <unrarun/unrarun.hpp>

#include "crypto/secure_zero.hpp"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <memory>
#include <new>
#include <string>
#include <string_view>
#include <utility>

namespace {

using unrarun::ErrorCode;

// Beyond unrarun's own codes, which are passed on as they are.
constexpr std::uint32_t kInternal = 100;
constexpr std::uint32_t kOutOfMemory = 101;

struct Failure {
    char *text;
    std::size_t capacity;

    std::uint32_t report(std::uint32_t code, std::string_view message) const noexcept {
        const std::size_t length = std::min(message.size(), capacity - 1);
        std::memcpy(text, message.data(), length);
        text[length] = '\0';
        return code;
    }
    std::uint32_t report(const unrarun::Error &error) const noexcept {
        return report(static_cast<std::uint32_t>(error.code), error.message);
    }
};

template <typename Action>
std::uint32_t guarded(const Failure &failure, Action action) noexcept {
    try {
        return action();
    } catch (const std::bad_alloc &) {
        return failure.report(kOutOfMemory, "out of memory");
    } catch (const std::exception &error) {
        return failure.report(kInternal, error.what());
    } catch (...) {
        return failure.report(kInternal, "unknown exception");
    }
}

// A callback failed. Rust keeps the reason.
std::unexpected<unrarun::Error> stopped() {
    return std::unexpected(unrarun::make_error(ErrorCode::Cancelled, "stopped"));
}

} // namespace

extern "C" {

struct toss_rar_source {
    void *context;
    // Read at an offset. Returns the count, zero at the end, negative on failure.
    std::ptrdiff_t (*read)(void *context, std::uint64_t offset, void *buffer, std::size_t capacity);
    std::uint64_t size;
};

struct toss_rar_limits {
    std::uint64_t dictionary_bytes;
    std::uint64_t file_bytes;
    std::uint64_t total_bytes;
    std::size_t entries;
};

struct toss_rar_entry {
    const char *name;
    std::size_t name_length;
    std::uint64_t size;
    std::uint8_t has_size;
    std::uint8_t is_directory;
    std::uint8_t is_link;
    std::uint8_t is_encrypted;
    std::uint8_t is_solid;
    std::uint8_t has_checksum;
};

struct toss_rar_visitor {
    void *context;
    // Returns whether to pass on the member's contents, negative to stop.
    int (*begin)(void *context, std::size_t index);
    // These return zero to go on.
    int (*write)(void *context, const void *data, std::size_t size);
    int (*end)(void *context, std::size_t index);
};

} // extern "C"

namespace {

class Source final : public unrarun::SeekableStream {
  public:
    explicit Source(const toss_rar_source &source) noexcept : source_(source) {}

    unrarun::Result<std::size_t> read(std::span<std::byte> out) override {
        const std::ptrdiff_t count =
            source_.read(source_.context, position_, out.data(), out.size());
        if (count < 0) {
            return stopped();
        }
        position_ += static_cast<std::uint64_t>(count);
        return static_cast<std::size_t>(count);
    }
    unrarun::VoidResult seek(std::uint64_t offset) override {
        position_ = offset;
        return {};
    }
    unrarun::Result<std::uint64_t> tell() const override { return position_; }
    unrarun::Result<std::uint64_t> size() const override { return source_.size; }

  private:
    toss_rar_source source_;
    std::uint64_t position_ = 0;
};

class Output final : public unrarun::Sink {
  public:
    explicit Output(const toss_rar_visitor &visitor) noexcept : visitor_(visitor) {}

    unrarun::VoidResult write(std::span<const std::byte> data) override {
        if (visitor_.write(visitor_.context, data.data(), data.size()) != 0) {
            return stopped();
        }
        return {};
    }

  private:
    const toss_rar_visitor &visitor_;
};

struct WipedOptions : unrarun::OpenOptions {
    ~WipedOptions() {
        if (password) {
            unrarun::detail::secure_wipe(*password);
        }
    }
};

} // namespace

extern "C" {

struct toss_rar {
    unrarun::Archive archive;
};

// `password` may be null. `text` must hold at least one byte.
std::uint32_t toss_rar_open(const toss_rar_source *source, const char *password,
                            std::size_t password_length, const toss_rar_limits *limits,
                            toss_rar **out, char *text, std::size_t text_capacity) {
    const Failure failure{text, text_capacity};
    return guarded(failure, [&]() -> std::uint32_t {
        WipedOptions options;
        if (password != nullptr) {
            options.password.emplace(password, password_length);
        }
        options.limits.max_dictionary_bytes = limits->dictionary_bytes;
        options.limits.max_entry_unpacked_bytes = limits->file_bytes;
        options.limits.max_total_unpacked_bytes = limits->total_bytes;
        options.limits.max_entries = limits->entries;
        // The most the format allows. A wrong password asks for a random size.
        options.limits.max_ppmd_memory_bytes = std::size_t{256} << 20;
        options.allow_sfx = false;
        options.open_volumes = false;
        auto archive = unrarun::Archive::open(std::make_shared<Source>(*source), options);
        if (!archive) {
            return failure.report(archive.error());
        }
        *out = new toss_rar{std::move(*archive)};
        return 0;
    });
}

void toss_rar_close(toss_rar *archive) { delete archive; }

int toss_rar_needs_password(const toss_rar *archive) { return archive->archive.needs_password(); }

int toss_rar_has_encrypted_headers(const toss_rar *archive) {
    return archive->archive.has_encrypted_headers();
}

int toss_rar_is_version_5(const toss_rar *archive) {
    return archive->archive.format() == unrarun::ArchiveFormat::Rar5;
}

std::size_t toss_rar_count(const toss_rar *archive) { return archive->archive.entries().size(); }

// `index` must be below the count. The name lives as long as the archive.
void toss_rar_entry_at(const toss_rar *archive, std::size_t index, toss_rar_entry *out) {
    const unrarun::EntryInfo &entry = archive->archive.entries()[index];
    out->name = entry.name.data();
    out->name_length = entry.name.size();
    out->size = entry.unpacked_size;
    out->has_size = !entry.size_unknown;
    out->is_directory = entry.is_directory;
    out->is_link = entry.is_link;
    out->is_encrypted = entry.is_encrypted;
    out->is_solid = entry.is_solid;
    out->has_checksum = entry.crc32.has_value() || entry.blake2sp.has_value();
}

// Visit all members in order. `end` follows a file only if its contents were
// passed on and its checksum, if any, was right.
std::uint32_t toss_rar_decode(toss_rar *archive, const toss_rar_visitor *visitor, char *text,
                              std::size_t text_capacity) {
    const Failure failure{text, text_capacity};
    return guarded(failure, [&]() -> std::uint32_t {
        Output output(*visitor);
        const auto begin = [&](std::size_t index,
                               const unrarun::EntryInfo &) -> unrarun::Result<unrarun::Sink *> {
            const int wanted = visitor->begin(visitor->context, index);
            if (wanted < 0) {
                return stopped();
            }
            return wanted != 0 ? &output : nullptr;
        };
        const auto end = [&](std::size_t index, const unrarun::EntryInfo &) -> unrarun::VoidResult {
            if (visitor->end(visitor->context, index) != 0) {
                return stopped();
            }
            return {};
        };
        const auto decoded = archive->archive.extract_stream(begin, end);
        return decoded ? 0 : failure.report(decoded.error());
    });
}

} // extern "C"
