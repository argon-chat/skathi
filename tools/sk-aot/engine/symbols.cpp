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
#include <wtf/text/CString.h>
#include <wtf/text/MakeString.h>
#include <wtf/text/StringBuilder.h>

using namespace JSC;

#if OS(DARWIN)
// Symbol inspection only reads tables. JSC's macOS VM cannot execute Mini's Cell32 image.
extern "C" void sk_aot_prepare_inspection()
{
    Options::initialize([] {
        Options::useAOT() = true;
        Options::useJIT() = false;
    });
}

extern "C" int32_t sk_aot_inspect_image(const uint8_t* bytes, size_t length, const uint8_t* identity)
{
    std::array<uint8_t, 16> expected;
    memcpy(expected.data(), identity, expected.size());
    std::span<const uint8_t> data { bytes, length };
    if (auto verdict = AOT::Image::check(data, expected); verdict != AOT::Wire::ImageVerdict::Accepted)
        return static_cast<int32_t>(verdict);
    const auto& header = *reinterpret_cast<const AOT::ImageHeader*>(bytes);
    auto image = AOT::Image::create(data, bytes + header.codeOffset);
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
