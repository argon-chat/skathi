// `sk-aot symbols`: what `sk symbolicate` needs to name the frames a crash report has inside an app's image.
#include "config.h"

#if ENABLE(AOT)

#include <JavaScriptCore/AOTFunctionDescription.h>
#include <JavaScriptCore/AOTImage.h>
#include <JavaScriptCore/AOTShownFrameFilter.h>
#include <JavaScriptCore/AOTStackTrace.h>
#include <JavaScriptCore/JSGlobalObject.h>
#include <JavaScriptCore/JSLock.h>
#include <JavaScriptCore/Options.h>
#include <JavaScriptCore/VM.h>
#include <vector>
#include <wtf/text/CString.h>
#include <wtf/text/MakeString.h>
#include <wtf/text/StringBuilder.h>

using namespace JSC;

#if OS(DARWIN) || OS(LINUX)
// Only inspect tables. JSC cannot run Mini's Cell32 images on macOS or PIC images on Linux.
extern "C" void sk_aot_prepare_inspection()
{
    Options::initialize([] {
        Options::useAOT() = true;
        Options::useJIT() = false;
    });
}

#if OS(LINUX) && !ENABLE(AOT_POSITION_INDEPENDENT_IMAGE)
// Linux JSC uses absolute StringImpl headers. Expand Mini's PIC records for inspection,
// keeping every offset reported to the symbolicator relative to the original image.
static size_t extraTableBytes;

static AOT::Wire::ImageVerdict inspectableImage(std::span<const uint8_t>& data, const std::array<uint8_t, 16>& expected)
{
    using namespace AOT;
    using Verdict = Wire::ImageVerdict;
    if (data.size() < sizeof(ImageHeader))
        return Verdict::Truncated;
    if (reinterpret_cast<uintptr_t>(data.data()) % imageSectionAlignment)
        return Verdict::Misaligned;
    const auto& input = *reinterpret_cast<const ImageHeader*>(data.data());
    static std::vector<uint8_t> storage;
    if (input.options.form() != ImageForm::PositionIndependent) {
        if (auto verdict = Image::check(data, expected); verdict != Verdict::Accepted)
            return verdict;
        storage.assign(data.begin(), data.end());
        relocateImage(storage, reinterpret_cast<uintptr_t>(storage.data()));
        data = storage;
        return Verdict::Accepted;
    }
    auto features = CPUFeatureSet::fromBits(input.options.targetFeatures);
    if (input.stamp != imageStamp(features, expected, ImageForm::PositionIndependent))
        return Verdict::StampMismatch;
    constexpr unsigned strings = static_cast<unsigned>(ImageSection::StringHeaders);
    auto section = input.sections[strings];
    size_t end = static_cast<size_t>(section.offset) + section.size;
    if (input.size != data.size() || section.offset < sizeof(ImageHeader) || end > input.codeOffset || input.codeOffset > data.size()
        || section.offset % imageSectionAlignment || section.size % sizeof(ImageStringRecord))
        return Verdict::MalformedTables;
    size_t count = section.size / sizeof(ImageStringRecord);
    size_t expanded = count * sizeof(ImageStringHeader);
    size_t delta = roundUpToMultipleOf<imagePageSize>(expanded - section.size);
    if (input.codeOffset + delta > UINT32_MAX)
        return Verdict::MalformedTables;
    storage.resize(data.size() + delta);
    memcpy(storage.data(), data.data(), section.offset);
    memcpy(storage.data() + end + delta, data.data() + end, data.size() - end);
    auto& header = *reinterpret_cast<ImageHeader*>(storage.data());
    header.options.imageForm = static_cast<uint8_t>(ImageForm::Absolute);
    header.stamp = imageStamp(features, expected);
    header.size += delta;
    header.codeOffset += delta;
    header.address = reinterpret_cast<uintptr_t>(storage.data());
    header.sections[strings].size = expanded;
    for (unsigned i = strings + 1; i < numberOfImageSections; ++i) {
        if (header.sections[i].offset < end || header.sections[i].offset > input.codeOffset)
            return Verdict::MalformedTables;
        header.sections[i].offset += delta;
    }
    if (auto verdict = Image::check(storage, expected); verdict != Verdict::Accepted)
        return verdict;
    auto list = header.sections[static_cast<unsigned>(ImageSection::LongStrings)];
    auto text = header.sections[static_cast<unsigned>(ImageSection::Text)];
    std::span words { reinterpret_cast<const uint32_t*>(storage.data() + list.offset), list.size / sizeof(uint32_t) };
    auto* records = reinterpret_cast<const ImageStringRecord*>(data.data() + section.offset);
    auto* headers = reinterpret_cast<ImageStringHeader*>(storage.data() + section.offset);
    for (size_t i = 0; i < count; ++i) {
        const auto& record = records[i];
        if (!record.hasText())
            continue;
        ImageLongString range { record.rangeOrIndex >> ImageString::lengthBits, record.rangeOrIndex & ImageString::lengthMask };
        if (!range.length) {
            if (range.offset >= words.size())
                return Verdict::MalformedTables;
            auto tail = words.subspan(range.offset);
            if (!(tail[0] & ImageString::lengthMask) && tail.size() < ImageListedString::maxNumberOfWords)
                return Verdict::MalformedTables;
            range = ImageListedString::read(tail);
        }
        if (range.offset > text.size || range.length > (text.size - range.offset) / (record.is16Bit() ? 2 : 1))
            return Verdict::MalformedTables;
        headers[i] = ImageStringHeader::create(header.address + text.offset + range.offset, range.length, record.hash(),
            record.is16Bit(), record.isAtom() ? StringImpl::StringAtom : StringImpl::StringNormal);
    }
    data = storage;
    extraTableBytes = delta;
    return Verdict::Accepted;
}
#endif

extern "C" int32_t sk_aot_inspect_image(const uint8_t* bytes, size_t length, const uint8_t* identity)
{
    std::array<uint8_t, 16> expected;
    memcpy(expected.data(), identity, expected.size());
    std::span<const uint8_t> data { bytes, length };
#if OS(LINUX) && !ENABLE(AOT_POSITION_INDEPENDENT_IMAGE)
    auto verdict = inspectableImage(data, expected);
#else
    auto verdict = AOT::Image::check(data, expected);
#endif
    if (verdict != AOT::Wire::ImageVerdict::Accepted)
        return static_cast<int32_t>(verdict);
    const auto& header = *reinterpret_cast<const AOT::ImageHeader*>(data.data());
    auto image = AOT::Image::create(data, data.data() + header.codeOffset);
    if (!image)
        return -1;
    AOT::Image::publish(std::move(image));
    return 0;
}
#endif

// Reading every offset as a return address would decode the tables of a function once a byte.
static bool endsInCall(const uint8_t* code, uint32_t at)
{
#if CPU(ARM64)
    if (at % 4 || at < 4)
        return false;
    uint32_t instruction;
    memcpy(&instruction, code + at - 4, sizeof(instruction));
    return (instruction & 0xfc000000) == 0x94000000 || (instruction & 0xfffffc1f) == 0xd63f0000;
#else
    if (at >= 5 && code[at - 5] == 0xe8)
        return true;
    for (uint32_t length = 2; length <= 7 && length <= at; ++length) {
        // FF /2, whatever its operand.
        if (code[at - length] == 0xff && (code[at - length + 1] & 0x38) == 0x10)
            return true;
    }
    return false;
#endif
}

static void appendName(StringBuilder& out, String&& name)
{
    out.append(name.isEmpty() ? "(anonymous)"_s : makeStringByReplacingAll(makeStringByReplacingAll(name, '\n', ' '), '\t', ' '));
}

static void appendPosition(StringBuilder& out, const std::optional<AOT::SourcePosition>& position)
{
    LineColumn place = position ? position->lineColumn : LineColumn { 0, 0 };
    out.append(place.line, '\t', place.column, '\t');
}

/// One line per function of the image, `F`, its offset in the image, its size, the line and column where it is written
/// and its name; then for each return address in it, one line per frame it stands for, innermost first: `C`, the offset
/// in the image, the line, the column and the name.
extern "C" int32_t sk_aot_describe_image(void* global, void* target, void (*write)(void* target, const uint8_t* text, size_t length))
{
    VM& vm = getVM(static_cast<JSGlobalObject*>(global));
    JSLockHolder lock(vm);
    const AOT::Image* image = AOT::Image::current();
    if (!image)
        return 1;
    const auto& header = image->header();
    for (uint32_t function = 0; function < header.counts.functions; ++function) {
        const uint8_t* code = image->codeOf(function);
        uint32_t size = static_cast<uint32_t>(image->sizeOfCodeOf(function));
        uint64_t start = header.codeOffset + (code - image->code().data());
#if OS(LINUX) && !ENABLE(AOT_POSITION_INDEPENDENT_IMAGE)
        start -= extraTableBytes;
#endif
        AOT::FunctionID root = image->rootFunctionOf(function);
        AOT::FunctionDescription described(root);
        StringBuilder out;
        out.append("F\t"_s, start, '\t', size, '\t');
        appendPosition(out, described.definition());
        appendName(out, described.stackTraceName(vm));
        out.append('\n');
        for (uint32_t offset = 1; offset <= size; ++offset) {
            if (!endsInCall(code, offset))
                continue;
            auto site = image->callSiteAt(function, offset);
            if (!site)
                continue;
            auto filter = AOT::ShownFrameFilter::showingWhateverIsOnTop(false);
            AOT::forEachShownFrame(AOT::CompiledFunctionID(function), *site, filter, [&](const AOT::TraceFrame& frame) {
                out.append("C\t"_s, start + offset, '\t');
                appendPosition(out, AOT::positionOf(frame));
                appendName(out, AOT::FunctionDescription(frame.function).stackTraceName(vm));
                out.append('\n');
            });
        }
        UTF8CString text = makeUTF8CString(out.toString());
        write(target, reinterpret_cast<const uint8_t*>(text.data()), text.length());
    }
    return 0;
}

#endif
