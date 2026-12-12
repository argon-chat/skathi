// The pinned WebKit is built for PIE. Emit its optimized bitcode as PIC before
// linking a shared engine so TLS accesses do not assume the main executable.
#include <llvm-c/Core.h>
#include <llvm-c/BitReader.h>
#include <llvm-c/DebugInfo.h>
#include <llvm-c/TargetMachine.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void fail(const char *file, const char *reason) {
    fprintf(stderr, "%s: %s\n", file, reason);
    exit(1);
}

static void clear_pie(LLVMModuleRef module) {
    const char *name = "llvm.module.flags";
    unsigned count = LLVMGetNamedMetadataNumOperands(module, name);
    LLVMValueRef *flags = calloc(count, sizeof(*flags));
    if (!flags && count) fail("LLVM module", "out of memory");
    LLVMGetNamedMetadataOperands(module, name, flags);
    for (unsigned i = 0; i < count; ++i) {
        LLVMValueRef operands[3];
        if (LLVMGetMDNodeNumOperands(flags[i]) != 3) continue;
        LLVMGetMDNodeOperands(flags[i], operands);
        unsigned len;
        const char *key = LLVMGetMDString(operands[1], &len);
        if (len == 9 && memcmp(key, "PIE Level", 9) == 0) {
            LLVMValueRef zero = LLVMConstInt(LLVMInt32Type(), 0, 0);
            LLVMReplaceMDNodeOperandWith(flags[i], 2, LLVMValueAsMetadata(zero));
        }
    }
    free(flags);
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    LLVMMemoryBufferRef input;
    LLVMModuleRef module;
    LLVMTargetRef target;
    char *err = NULL;
    if (LLVMCreateMemoryBufferWithContentsOfFile(argv[1], &input, &err)) fail(argv[1], err);
    if (LLVMParseBitcode2(input, &module)) fail(argv[1], "cannot read WebKit bitcode");
    clear_pie(module);
    // JSC bounds its fault handler's code range by the image base and etext.
    // GNU ld provides __executable_start only for executables. Use this DSO's ELF header.
    LLVMValueRef base = LLVMGetNamedGlobal(module, "__executable_start");
    if (base && LLVMIsDeclaration(base)) {
        LLVMSetValueName2(base, "__ehdr_start", sizeof("__ehdr_start") - 1);
    }
    LLVMStripModuleDebugInfo(module);
    LLVMInitializeNativeTarget();
    LLVMInitializeNativeAsmPrinter();
    LLVMInitializeNativeAsmParser();
    const char *triple = LLVMGetTarget(module);
    if (LLVMGetTargetFromTriple(triple, &target, &err)) fail(argv[1], err);
    LLVMTargetMachineRef machine = LLVMCreateTargetMachine(target, triple, "generic", "",
        LLVMCodeGenLevelDefault, LLVMRelocPIC, LLVMCodeModelDefault);
    if (!machine) fail(triple, "cannot create target machine");
    if (LLVMTargetMachineEmitToFile(machine, module, argv[2], LLVMObjectFile, &err)) fail(argv[1], err);
    return 0;
}
