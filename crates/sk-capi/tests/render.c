#define COBJMACROS
#include <d3d11_1.h>
#include <dxgi1_2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "skathi.h"

#pragma comment(lib, "d3d11.lib")
#pragma comment(lib, "dxguid.lib")

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); exit(1); } } while (0)

static skathi_slice text(const char *s) {
    return (skathi_slice){(const uint8_t *)s, strlen(s)};
}

static void check(skathi_result result) {
    if (result.message.len) {
        fprintf(stderr, "%.*s\n", (int)result.message.len, (const char *)result.message.data);
    }
    CHECK(result.status == SKATHI_OK);
    skathi_result_free(result);
}

static void present(const skathi_surface *surface) {
    ID3D11Device *device = NULL;
    ID3D11DeviceContext *context = NULL;
    if (!(skathi_surface_capabilities(surface) & SKATHI_WINDOWS_KEYED) ||
        FAILED(D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                                 NULL, 0, D3D11_SDK_VERSION, &device, NULL, &context))) {
        puts("No hardware D3D11 shared texture provider");
        return;
    }
    D3D11_TEXTURE2D_DESC desc = {
        .Width = 2, .Height = 2, .MipLevels = 1, .ArraySize = 1,
        .Format = DXGI_FORMAT_B8G8R8A8_UNORM, .SampleDesc = {1, 0},
        .Usage = D3D11_USAGE_DEFAULT,
        .BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        .MiscFlags = D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX | D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    };
    uint32_t pixels[] = {0xffff0000, 0xff00ff00, 0xff0000ff, 0xffffffff};
    D3D11_SUBRESOURCE_DATA initial = {.pSysMem = pixels, .SysMemPitch = 8};
    ID3D11Texture2D *image = NULL;
    CHECK(SUCCEEDED(ID3D11Device_CreateTexture2D(device, &desc, &initial, &image)));
    IDXGIResource1 *resource = NULL;
    IDXGIKeyedMutex *mutex = NULL;
    CHECK(SUCCEEDED(ID3D11Texture2D_QueryInterface(image, &IID_IDXGIResource1, (void **)&resource)));
    CHECK(SUCCEEDED(ID3D11Texture2D_QueryInterface(image, &IID_IDXGIKeyedMutex, (void **)&mutex)));
    HANDLE shared = NULL;
    CHECK(SUCCEEDED(IDXGIResource1_CreateSharedHandle(resource, NULL,
        DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE, NULL, &shared)));
    CHECK(IDXGIKeyedMutex_AcquireSync(mutex, 0, 1000) == S_OK);
    ID3D11DeviceContext_Flush(context);
    CHECK(IDXGIKeyedMutex_ReleaseSync(mutex, 1) == S_OK);

    skathi_texture texture = {
        .kind = SKATHI_WINDOWS_KEYED,
        .handle = (uint64_t)(uintptr_t)shared,
        .acquire = 1, .release = 2,
    };
    uint64_t frame = 0;
    check(skathi_surface_present_shared(surface, &texture, &frame));
    CHECK(frame != 0);
    CHECK(IDXGIKeyedMutex_AcquireSync(mutex, 2, 2000) == S_OK);
    CHECK(IDXGIKeyedMutex_ReleaseSync(mutex, 0) == S_OK);
    IDXGIKeyedMutex_Release(mutex);
    CHECK(CloseHandle(shared));
    IDXGIResource1_Release(resource);
    ID3D11Texture2D_Release(image);
    ID3D11DeviceContext_Release(context);
    ID3D11Device_Release(device);
    puts("D3D11 shared texture presented and released");
}

int main(int argc, char **argv) {
    CHECK(argc == 2);
    skathi_options options = {.payload_file = text(argv[1]), .flags = SKATHI_NO_ACTIVATE};
    skathi_handle *handle = NULL;
    check(skathi_start(&options, &handle));
    check(skathi_wait_ready(handle));
    const skathi_surface *surface = NULL;
    check(skathi_surface_open(handle, text("producer"), &surface));
    present(surface);
    skathi_close(handle);
    check(skathi_wait(handle));
    skathi_surface_release(surface);
    skathi_release(handle);
    puts("C surface host returned");
    return 0;
}
