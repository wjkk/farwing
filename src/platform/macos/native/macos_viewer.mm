// Farwing macOS native viewer media & GPU bridge:
// - VideoToolbox H.264 / HEVC Annex-B decoder -> IOSurface-backed CVPixelBuffer
// - Metal SDR / EDR video and egui HUD presentation

#import <AppKit/AppKit.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <VideoToolbox/VideoToolbox.h>

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <vector>

namespace {

// ============================================================================
// Annex-B NALU parser & VideoToolbox hardware decoder
// ============================================================================

struct NaluSlice {
    const uint8_t* ptr;
    size_t len;
};

static std::vector<NaluSlice> split_annex_b(const uint8_t* data, size_t len) {
    std::vector<NaluSlice> out;
    size_t i = 0;
    auto find_start = [&](size_t from, size_t& sc_len) -> size_t {
        for (size_t p = from; p + 2 < len; ++p) {
            if (data[p] == 0 && data[p + 1] == 0) {
                if (data[p + 2] == 1) {
                    sc_len = 3;
                    return p;
                }
                if (p + 3 < len && data[p + 2] == 0 && data[p + 3] == 1) {
                    sc_len = 4;
                    return p;
                }
            }
        }
        sc_len = 0;
        return len;
    };

    size_t sc_len = 0;
    size_t start = find_start(0, sc_len);
    while (start < len) {
        size_t nalu_begin = start + sc_len;
        size_t next_sc_len = 0;
        size_t next = find_start(nalu_begin, next_sc_len);
        size_t nalu_end = next;
        while (nalu_end > nalu_begin && data[nalu_end - 1] == 0) {
            --nalu_end;
        }
        if (nalu_end > nalu_begin) {
            out.push_back(NaluSlice{data + nalu_begin, nalu_end - nalu_begin});
        }
        start = next;
        sc_len = next_sc_len;
    }
    return out;
}

struct FwVtDecoder {
    bool is_hevc = false;
    bool hardware = false;
    CMVideoFormatDescriptionRef format_desc = nullptr;
    VTDecompressionSessionRef session = nullptr;

    std::vector<uint8_t> vps;
    std::vector<uint8_t> sps;
    std::vector<uint8_t> pps;

    std::mutex out_mu;
    CVPixelBufferRef last_pixel_buffer = nullptr;
    OSStatus last_status = noErr;

    void release_session() {
        if (session) {
            VTDecompressionSessionWaitForAsynchronousFrames(session);
            VTDecompressionSessionInvalidate(session);
            CFRelease(session);
            session = nullptr;
        }
        if (format_desc) {
            CFRelease(format_desc);
            format_desc = nullptr;
        }
    }

    ~FwVtDecoder() {
        release_session();
        std::lock_guard<std::mutex> lock(out_mu);
        if (last_pixel_buffer) {
            CFRelease(last_pixel_buffer);
            last_pixel_buffer = nullptr;
        }
    }
};

static void vt_decode_callback(
    void* decompressionOutputRefCon,
    void* sourceFrameRefCon,
    OSStatus status,
    VTDecodeInfoFlags infoFlags,
    CVImageBufferRef imageBuffer,
    CMTime presentationTimeStamp,
    CMTime presentationDuration
) {
    (void)sourceFrameRefCon;
    (void)infoFlags;
    (void)presentationTimeStamp;
    (void)presentationDuration;
    auto* dec = static_cast<FwVtDecoder*>(decompressionOutputRefCon);
    if (!dec) return;
    std::lock_guard<std::mutex> lock(dec->out_mu);
    dec->last_status = status;
    if (status == noErr && imageBuffer) {
        if (dec->last_pixel_buffer) {
            CFRelease(dec->last_pixel_buffer);
        }
        CFRetain(imageBuffer);
        dec->last_pixel_buffer = imageBuffer;
    }
}

static OSStatus rebuild_vt_decoder(FwVtDecoder* dec) {
    dec->release_session();

    OSStatus status = noErr;
    if (!dec->is_hevc) {
        if (dec->sps.empty() || dec->pps.empty()) {
            return kVTParameterErr;
        }
        const uint8_t* ptrs[2] = {dec->sps.data(), dec->pps.data()};
        const size_t sizes[2] = {dec->sps.size(), dec->pps.size()};
        status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
            kCFAllocatorDefault, 2, ptrs, sizes, 4, &dec->format_desc
        );
    } else {
        if (dec->vps.empty() || dec->sps.empty() || dec->pps.empty()) {
            return kVTParameterErr;
        }
        const uint8_t* ptrs[3] = {dec->vps.data(), dec->sps.data(), dec->pps.data()};
        const size_t sizes[3] = {dec->vps.size(), dec->sps.size(), dec->pps.size()};
        status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
            kCFAllocatorDefault, 3, ptrs, sizes, 4, nullptr, &dec->format_desc
        );
    }
    if (status != noErr || !dec->format_desc) {
        return status != noErr ? status : -1;
    }

    NSDictionary* decoderSpec = @{
        (__bridge NSString*)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder : @YES,
    };
    NSDictionary* extensions = (__bridge NSDictionary*)CMFormatDescriptionGetExtensions(dec->format_desc);
    bool tenBit = false;
    if (@available(macOS 12.0, *)) {
        tenBit = [extensions[(__bridge NSString*)kCMFormatDescriptionExtension_BitsPerComponent] intValue] >= 10;
    }
    id chroma = extensions[(__bridge NSString*)kCVImageBufferChromaSubsamplingKey];
    bool fullChroma = [chroma isEqual:@"4:4:4"] || [chroma isEqual:@"444"] || [chroma isEqual:@444];
    if (dec->is_hevc) {
        // HEVCDecoderConfigurationRecord: chromaFormat and bitDepthLumaMinus8.
        // CoreMedia does not always publish the corresponding top-level extensions.
        NSDictionary* atoms = extensions[(__bridge NSString*)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms];
        NSData* config = atoms[@"hvcC"];
        if ([config isKindOfClass:NSData.class] && config.length >= 23) {
            const auto* bytes = static_cast<const uint8_t*>(config.bytes);
            fullChroma |= (bytes[16] & 3) == 3;
            tenBit |= (bytes[17] & 7) >= 2;
        }
    }

    VTDecompressionOutputCallbackRecord cb;
    cb.decompressionOutputCallback = vt_decode_callback;
    cb.decompressionOutputRefCon = dec;

    auto create = [&](OSType format) {
        NSDictionary* destAttrs = @{
            (__bridge NSString*)kCVPixelBufferPixelFormatTypeKey : @(format),
            (__bridge NSString*)kCVPixelBufferMetalCompatibilityKey : @YES,
            (__bridge NSString*)kCVPixelBufferIOSurfacePropertiesKey : @{},
        };
        OSStatus result = VTDecompressionSessionCreate(
            kCFAllocatorDefault, dec->format_desc, (__bridge CFDictionaryRef)decoderSpec,
            (__bridge CFDictionaryRef)destAttrs, &cb, &dec->session
        );
        if (result != noErr && dec->session) {
            VTDecompressionSessionInvalidate(dec->session);
            CFRelease(dec->session);
            dec->session = nullptr;
        }
        return result;
    };
    if (fullChroma) {
        if (tenBit) status = create(kCVPixelFormatType_64RGBAHalf);
        if (!dec->session) status = create(kCVPixelFormatType_32BGRA);
    } else if (tenBit) {
        status = create(kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange);
    }
    if (!dec->session) status = create(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    if (status != noErr || !dec->session) {
        dec->release_session();
        return status != noErr ? status : -1;
    }

    VTSessionSetProperty(dec->session, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);

    CFBooleanRef usingHw = nullptr;
    if (VTSessionCopyProperty(
            dec->session,
            kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
            kCFAllocatorDefault,
            &usingHw
        ) == noErr && usingHw) {
        dec->hardware = CFBooleanGetValue(usingHw);
        CFRelease(usingHw);
    } else {
        dec->hardware = false;
    }
    return noErr;
}

// ============================================================================
// Metal zero-copy video + egui HUD presenter
// ============================================================================

static NSString* const kFarwingMetalShaders = @R"(
#include <metal_stdlib>
using namespace metal;

struct VideoOut {
    float4 pos [[position]];
    float2 uv;
};

struct VideoRect {
    float4 rect; // (left, bottom, right, top) in NDC [-1, 1]
};

vertex VideoOut video_vs(uint vid [[vertex_id]], constant VideoRect& u [[buffer(0)]]) {
    const float2 corners[4] = {
        float2(u.rect.x, u.rect.w), // top-left
        float2(u.rect.z, u.rect.w), // top-right
        float2(u.rect.x, u.rect.y), // bottom-left
        float2(u.rect.z, u.rect.y), // bottom-right
    };
    const float2 uvs[4] = {
        float2(0.0, 0.0),
        float2(1.0, 0.0),
        float2(0.0, 1.0),
        float2(1.0, 1.0),
    };
    VideoOut out;
    out.pos = float4(corners[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}

fragment float4 video_nv12_fs(
    VideoOut in [[stage_in]],
    texture2d<float> texY [[texture(0)]],
    texture2d<float> texUV [[texture(1)]],
    sampler samp [[sampler(0)]]
) {
    // BT.709 video-range NV12 -> sRGB
    float y = texY.sample(samp, in.uv).r;
    float2 uv = texUV.sample(samp, in.uv).rg;
    float yScaled = (y - (16.0 / 255.0)) * (255.0 / 219.0);
    float cb = (uv.x - (128.0 / 255.0)) * (255.0 / 224.0);
    float cr = (uv.y - (128.0 / 255.0)) * (255.0 / 224.0);

    float r = yScaled + 1.5748 * cr;
    float g = yScaled - 0.187324 * cb - 0.468124 * cr;
    float b = yScaled + 1.8556 * cb;
    return float4(saturate(float3(r, g, b)), 1.0);
}

// Transfer 1 = ST 2084 PQ, 2 = HLG. EDR uses 1.0 for reference white (203 nits).
float3 hdr_to_p3(float3 signal, uint transfer) {
    signal = saturate(signal);
    float3 rgb;
    if (transfer == 1) {
        float3 p = pow(signal, float3(32.0 / 2523.0));
        float3 ratio = max(p - 3424.0 / 4096.0, 0.0) / (2413.0 / 128.0 - 2392.0 / 128.0 * p);
        rgb = pow(ratio, float3(16384.0 / 2610.0)) * (10000.0 / 203.0);
    } else {
        float3 scene = select((exp((signal - 0.55991073) / 0.17883277) + 0.28466892) / 12.0,
                              signal * signal / 3.0, signal <= 0.5);
        float luminance = dot(scene, float3(0.2627, 0.6780, 0.0593));
        rgb = scene * pow(luminance, 0.2) * (1000.0 / 203.0);
    }
    // Linear Rec.2020 -> Display P3 (D65), retaining out-of-gamut and >1 values.
    return float3(dot(rgb, float3(1.343578, -0.282180, -0.061398)),
                  dot(rgb, float3(-0.065298, 1.075788, -0.010490)),
                  dot(rgb, float3(0.002822, -0.019598, 1.016777)));
}

fragment float4 video_p010_fs(
    VideoOut in [[stage_in]],
    texture2d<float> texY [[texture(0)]],
    texture2d<float> texUV [[texture(1)]],
    sampler samp [[sampler(0)]],
    constant uint& transfer [[buffer(0)]]
) {
    // P010 stores ten video-range bits in the most significant bits of each word.
    float y = (texY.sample(samp, in.uv).r * (65535.0 / 64.0) - 64.0) / 876.0;
    float2 uv = (texUV.sample(samp, in.uv).rg * (65535.0 / 64.0) - 512.0) / 896.0;
    if (transfer == 0) {
        float3 rgb = y + float3(1.5748 * uv.y, -0.187324 * uv.x - 0.468124 * uv.y, 1.8556 * uv.x);
        return float4(saturate(rgb), 1.0);
    }
    float3 rgb = y + float3(1.4746 * uv.y, -0.164553 * uv.x - 0.571353 * uv.y, 1.8814 * uv.x);
    return float4(hdr_to_p3(rgb, transfer), 1.0);
}

fragment float4 video_bgra_fs(
    VideoOut in [[stage_in]],
    texture2d<float> tex [[texture(0)]],
    sampler samp [[sampler(0)]],
    constant uint& transfer [[buffer(0)]]
) {
    float3 rgb = tex.sample(samp, in.uv).rgb;
    return float4(transfer == 0 ? rgb : hdr_to_p3(rgb, transfer), 1.0);
}

struct EguiVertex {
    packed_float2 pos;
    packed_float2 uv;
    uchar4 color;
};

struct EguiUniforms {
    float2 screen_points;
};

struct EguiOut {
    float4 pos [[position]];
    float2 uv;
    float4 color;
};

vertex EguiOut egui_vs(
    uint vid [[vertex_id]],
    const device EguiVertex* verts [[buffer(0)]],
    constant EguiUniforms& u [[buffer(1)]]
) {
    EguiVertex v = verts[vid];
    float2 ndc = float2(
        (v.pos.x / u.screen_points.x) * 2.0 - 1.0,
        1.0 - (v.pos.y / u.screen_points.y) * 2.0
    );
    EguiOut out;
    out.pos = float4(ndc, 0.0, 1.0);
    out.uv = v.uv;
    out.color = float4(v.color) / 255.0;
    return out;
}

fragment float4 egui_fs(
    EguiOut in [[stage_in]],
    texture2d<float> tex [[texture(0)]],
    sampler samp [[sampler(0)]]
) {
    float4 t = tex.sample(samp, in.uv);
    return t * in.color;
}

fragment float4 egui_edr_fs(
    EguiOut in [[stage_in]],
    texture2d<float> tex [[texture(0)]],
    sampler samp [[sampler(0)]]
) {
    float4 c = tex.sample(samp, in.uv) * in.color;
    float3 s = c.rgb / max(c.a, 1.0 / 255.0);
    float3 rgb = select(pow((s + 0.055) / 1.055, float3(2.4)), s / 12.92, s <= 0.04045);
    float3 p3 = float3(dot(rgb, float3(0.822593, 0.177534, 0.0)),
                       dot(rgb, float3(0.033200, 0.966784, 0.0)),
                       dot(rgb, float3(0.017085, 0.072396, 0.910301)));
    return float4(p3 * c.a, c.a);
}
)";

struct Pipelines {
    id<MTLRenderPipelineState> p010 = nil;
    id<MTLRenderPipelineState> bgra = nil;
    id<MTLRenderPipelineState> egui = nil;
};

struct FwMetalView {
    id<MTLDevice> device = nil;
    id<MTLCommandQueue> queue = nil;
    CAMetalLayer* layer = nil;
    CVMetalTextureCacheRef texture_cache = nullptr;
    id<MTLRenderPipelineState> nv12 = nil;
    Pipelines sdr, edr;
    bool hdr = false;
    id<MTLSamplerState> linear_sampler = nil;
    NSMutableDictionary<NSNumber*, id<MTLTexture>>* egui_textures = nil;
    uint32_t width_px = 1;
    uint32_t height_px = 1;
    float scale = 1.0f;
    bool snapshot_enabled = false;
    bool snapshot_saved = false;
    uint32_t snapshot_frames = 0;

    ~FwMetalView() {
        if (texture_cache) {
            CVMetalTextureCacheFlush(texture_cache, 0);
            CFRelease(texture_cache);
            texture_cache = nullptr;
        }
        [egui_textures removeAllObjects];
    }
};

} // namespace

// ---- Click-through host annotations ----
extern "C" bool fw_macos_host_pump() {
    @autoreleasepool {
        if (![NSThread isMainThread]) return false;
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0, false);
        [NSApp updateWindows];
        for (NSWindow* window in NSApp.windows) {
            if (window.visible) return true;
        }
        return false;
    }
}

struct FwLine { uint32_t color; float width; size_t count; };
struct FwPoint { float x, y; };

@interface FwInkScene : NSObject
@property(nonatomic) uint32_t board;
@property(nonatomic, strong) NSData* lines;
@property(nonatomic, strong) NSData* points;
@end
@implementation FwInkScene
@end

static NSColor* inkColor(uint32_t argb) {
    return [NSColor colorWithSRGBRed:((argb >> 16) & 255) / 255.0
                               green:((argb >> 8) & 255) / 255.0
                                blue:(argb & 255) / 255.0 alpha:(argb >> 24) / 255.0];
}

@interface FwInkView : NSView
@property(nonatomic, strong) FwInkScene* scene;
@end

@implementation FwInkView
- (BOOL)isFlipped { return YES; }
- (void)drawRect:(NSRect)rect {
    NSRectFillUsingOperation(rect, NSCompositingOperationClear);
    if (self.scene.board) {
        [inkColor(self.scene.board) setFill];
        NSRectFill(rect);
    }
    const auto* lines = static_cast<const FwLine*>(self.scene.lines.bytes);
    const auto* points = static_cast<const FwPoint*>(self.scene.points.bytes);
    const size_t total_points = self.scene.points.length / sizeof(FwPoint);
    size_t offset = 0;
    const auto size = self.bounds.size;
    auto position = [size](FwPoint p) { return NSMakePoint(p.x * size.width, p.y * size.height); };
    for (size_t i = 0; i < self.scene.lines.length / sizeof(FwLine); ++i) {
        const auto& line = lines[i];
        if (line.count == 0) continue;
        if (line.count > total_points - offset) break;
        const FwPoint* stroke_points = points + offset;
        [inkColor(line.color) set];
        NSPoint start = position(stroke_points[0]);
        if (line.count == 1) {
            NSRect dot = NSMakeRect(start.x - line.width / 2, start.y - line.width / 2, line.width, line.width);
            [[NSBezierPath bezierPathWithOvalInRect:dot] fill];
        } else {
            NSBezierPath* path = [NSBezierPath bezierPath];
            path.lineWidth = line.width;
            path.lineCapStyle = NSLineCapStyleRound;
            path.lineJoinStyle = NSLineJoinStyleRound;
            [path moveToPoint:start];
            for (size_t j = 1; j < line.count; ++j) [path lineToPoint:position(stroke_points[j])];
            [path stroke];
        }
        offset += line.count;
    }
}
@end

@interface FwOverlay : NSObject
@property(nonatomic, strong) NSWindow* window;
@property(nonatomic, strong) FwInkScene* pending;
@end
@implementation FwOverlay
@end

extern "C" void* fw_macos_overlay_create() {
    return (__bridge_retained void*)[FwOverlay new];
}

extern "C" void fw_macos_overlay_update(void* handle, uint32_t display, uint32_t board,
                                       const FwLine* lines, size_t count,
                                       const FwPoint* points, size_t point_count) {
    @autoreleasepool {
        FwOverlay* overlay = (__bridge FwOverlay*)handle;
        FwInkScene* scene = [FwInkScene new];
        scene.board = board;
        scene.lines = [NSData dataWithBytes:lines length:count * sizeof(FwLine)];
        scene.points = [NSData dataWithBytes:points length:point_count * sizeof(FwPoint)];
        // Coalesce queued snapshots while the main thread is busy.
        @synchronized (overlay) {
            BOOL queued = overlay.pending != nil;
            overlay.pending = scene;
            if (queued) return;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            FwInkScene* latest;
            @synchronized (overlay) {
                latest = overlay.pending;
                overlay.pending = nil;
            }
            if (!latest) return;
            NSScreen* target = nil;
            for (NSScreen* screen in NSScreen.screens) {
                if ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] == display) {
                    target = screen;
                    break;
                }
            }
            if (!target) {
                [overlay.window orderOut:nil];
                return;
            }
            if (!overlay.window) {
                if (!NSApp) {
                    [NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyAccessory];
                }
                NSWindow* window = [[NSWindow alloc] initWithContentRect:target.frame
                    styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
                window.releasedWhenClosed = NO;
                window.backgroundColor = NSColor.clearColor;
                window.opaque = NO;
                window.hasShadow = NO;
                window.ignoresMouseEvents = YES;
                window.level = NSScreenSaverWindowLevel;
                window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                    NSWindowCollectionBehaviorStationary | NSWindowCollectionBehaviorIgnoresCycle;
                window.contentView = [[FwInkView alloc] initWithFrame:NSMakeRect(0, 0,
                    target.frame.size.width, target.frame.size.height)];
                overlay.window = window;
            }
            [overlay.window setFrame:target.frame display:NO];
            FwInkView* view = (FwInkView*)overlay.window.contentView;
            view.scene = latest;
            view.needsDisplay = YES;
            [overlay.window orderFrontRegardless];
            [overlay.window displayIfNeeded];
        });
    }
}

extern "C" void fw_macos_overlay_destroy(void* handle) {
    FwOverlay* overlay = (__bridge_transfer FwOverlay*)handle;
    @synchronized (overlay) { overlay.pending = nil; }
    dispatch_async(dispatch_get_main_queue(), ^{
        [overlay.window close];
        overlay.window = nil;
    });
}

struct FwEguiVertexC {
    float x;
    float y;
    float u;
    float v;
    uint8_t r;
    uint8_t g;
    uint8_t b;
    uint8_t a;
};

struct FwEguiMeshC {
    uint64_t texture_id;
    uint32_t clip_x;
    uint32_t clip_y;
    uint32_t clip_w;
    uint32_t clip_h;
    const FwEguiVertexC* vertices;
    size_t vertex_count;
    const uint32_t* indices;
    size_t index_count;
};

extern "C" {

// ---- VideoToolbox decoder FFI ----

void* fw_vt_decoder_create(uint32_t codec_id) {
    auto* dec = new FwVtDecoder();
    dec->is_hevc = (codec_id == 1);
    return dec;
}

void fw_vt_decoder_destroy(void* handle) {
    delete static_cast<FwVtDecoder*>(handle);
}

int32_t fw_vt_decoder_decode_annex_b(
    void* handle,
    const uint8_t* data,
    size_t len,
    int64_t pts_100ns,
    void** out_pixel_buffer,
    uint32_t* out_width,
    uint32_t* out_height,
    bool* out_hardware
) {
    if (!handle || !data || len == 0 || !out_pixel_buffer) {
        return -1;
    }
    *out_pixel_buffer = nullptr;
    if (out_width) *out_width = 0;
    if (out_height) *out_height = 0;

    auto* dec = static_cast<FwVtDecoder*>(handle);
    auto nalus = split_annex_b(data, len);
    if (nalus.empty()) {
        return 0;
    }

    bool params_changed = false;
    std::vector<uint8_t> avcc_payload;
    avcc_payload.reserve(len + nalus.size() * 4);

    for (const auto& n : nalus) {
        if (n.len == 0) continue;
        if (!dec->is_hevc) {
            uint8_t nalu_type = n.ptr[0] & 0x1F;
            if (nalu_type == 7) {
                if (dec->sps.size() != n.len || std::memcmp(dec->sps.data(), n.ptr, n.len) != 0) {
                    dec->sps.assign(n.ptr, n.ptr + n.len);
                    params_changed = true;
                }
                continue;
            }
            if (nalu_type == 8) {
                if (dec->pps.size() != n.len || std::memcmp(dec->pps.data(), n.ptr, n.len) != 0) {
                    dec->pps.assign(n.ptr, n.ptr + n.len);
                    params_changed = true;
                }
                continue;
            }
            if (nalu_type == 9) {
                // Skip AUD
                continue;
            }
        } else {
            uint8_t nalu_type = (n.ptr[0] >> 1) & 0x3F;
            if (nalu_type == 32) {
                if (dec->vps.size() != n.len || std::memcmp(dec->vps.data(), n.ptr, n.len) != 0) {
                    dec->vps.assign(n.ptr, n.ptr + n.len);
                    params_changed = true;
                }
                continue;
            }
            if (nalu_type == 33) {
                if (dec->sps.size() != n.len || std::memcmp(dec->sps.data(), n.ptr, n.len) != 0) {
                    dec->sps.assign(n.ptr, n.ptr + n.len);
                    params_changed = true;
                }
                continue;
            }
            if (nalu_type == 34) {
                if (dec->pps.size() != n.len || std::memcmp(dec->pps.data(), n.ptr, n.len) != 0) {
                    dec->pps.assign(n.ptr, n.ptr + n.len);
                    params_changed = true;
                }
                continue;
            }
            if (nalu_type == 35) {
                // Skip AUD
                continue;
            }
        }

        uint32_t be_len = CFSwapInt32HostToBig(static_cast<uint32_t>(n.len));
        const uint8_t* len_bytes = reinterpret_cast<const uint8_t*>(&be_len);
        avcc_payload.insert(avcc_payload.end(), len_bytes, len_bytes + 4);
        avcc_payload.insert(avcc_payload.end(), n.ptr, n.ptr + n.len);
    }

    if (params_changed || !dec->session) {
        bool ready = !dec->is_hevc
            ? (!dec->sps.empty() && !dec->pps.empty())
            : (!dec->vps.empty() && !dec->sps.empty() && !dec->pps.empty());
        if (!ready) {
            return 0; // Wait for parameter sets / keyframe
        }
        OSStatus rebuild_rc = rebuild_vt_decoder(dec);
        if (rebuild_rc != noErr) {
            return static_cast<int32_t>(rebuild_rc);
        }
    }

    if (out_hardware) {
        *out_hardware = dec->hardware;
    }
    if (avcc_payload.empty()) {
        return 0;
    }

    CMBlockBufferRef block_buf = nullptr;
    OSStatus status = CMBlockBufferCreateWithMemoryBlock(
        kCFAllocatorDefault,
        nullptr,
        avcc_payload.size(),
        kCFAllocatorDefault,
        nullptr,
        0,
        avcc_payload.size(),
        0,
        &block_buf
    );
    if (status != noErr || !block_buf) {
        return static_cast<int32_t>(status != noErr ? status : -2);
    }
    status = CMBlockBufferReplaceDataBytes(
        avcc_payload.data(), block_buf, 0, avcc_payload.size()
    );
    if (status != noErr) {
        CFRelease(block_buf);
        return static_cast<int32_t>(status);
    }

    CMSampleBufferRef sample_buf = nullptr;
    const size_t sample_size = avcc_payload.size();
    CMSampleTimingInfo timing = kCMTimingInfoInvalid;
    timing.presentationTimeStamp = CMTimeMake(pts_100ns, 10000000);
    status = CMSampleBufferCreateReady(
        kCFAllocatorDefault,
        block_buf,
        dec->format_desc,
        1,
        1,
        &timing,
        1,
        &sample_size,
        &sample_buf
    );
    CFRelease(block_buf);
    if (status != noErr || !sample_buf) {
        return static_cast<int32_t>(status != noErr ? status : -3);
    }

    {
        std::lock_guard<std::mutex> lock(dec->out_mu);
        if (dec->last_pixel_buffer) {
            CFRelease(dec->last_pixel_buffer);
            dec->last_pixel_buffer = nullptr;
        }
        dec->last_status = noErr;
    }

    VTDecodeInfoFlags flags_out = 0;
    status = VTDecompressionSessionDecodeFrame(dec->session, sample_buf, 0, nullptr, &flags_out);
    CFRelease(sample_buf);
    if (status != noErr) {
        return static_cast<int32_t>(status);
    }
    VTDecompressionSessionWaitForAsynchronousFrames(dec->session);

    std::lock_guard<std::mutex> lock(dec->out_mu);
    if (dec->last_status != noErr) {
        return static_cast<int32_t>(dec->last_status);
    }
    if (dec->last_pixel_buffer) {
        CVPixelBufferRef pb = dec->last_pixel_buffer;
        dec->last_pixel_buffer = nullptr; // transfer ownership to Rust
        if (out_width) *out_width = static_cast<uint32_t>(CVPixelBufferGetWidth(pb));
        if (out_height) *out_height = static_cast<uint32_t>(CVPixelBufferGetHeight(pb));
        *out_pixel_buffer = pb;
    }
    return 0;
}

bool fw_cv_pixel_buffer_inspect(
    void* cv_pixel_buffer,
    uint32_t* out_width,
    uint32_t* out_height,
    uint32_t* out_pixel_format,
    bool* out_has_nonzero_luma
) {
    if (!cv_pixel_buffer) return false;
    CVPixelBufferRef pb = static_cast<CVPixelBufferRef>(cv_pixel_buffer);
    if (out_width) *out_width = static_cast<uint32_t>(CVPixelBufferGetWidth(pb));
    if (out_height) *out_height = static_cast<uint32_t>(CVPixelBufferGetHeight(pb));
    if (out_pixel_format) *out_pixel_format = CVPixelBufferGetPixelFormatType(pb);
    if (out_has_nonzero_luma) {
        *out_has_nonzero_luma = false;
        if (CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess) {
            const uint8_t* y_plane = static_cast<const uint8_t*>(CVPixelBufferGetBaseAddressOfPlane(pb, 0));
            size_t rows = CVPixelBufferGetHeightOfPlane(pb, 0);
            size_t bpr = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
            size_t w = CVPixelBufferGetWidthOfPlane(pb, 0);
            if (y_plane && rows > 0 && w > 0) {
                for (size_t r = 0; r < rows && !*out_has_nonzero_luma; r += std::max<size_t>(1, rows / 16)) {
                    const uint8_t* row = y_plane + r * bpr;
                    for (size_t c = 0; c < w; c += std::max<size_t>(1, w / 32)) {
                        if (row[c] > 16) {
                            *out_has_nonzero_luma = true;
                            break;
                        }
                    }
                }
            }
            CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
        }
    }
    return true;
}

// ---- Metal Zero-Copy Presenter FFI ----

void* fw_metal_view_create(void* ns_view_ptr, uint32_t width_px, uint32_t height_px, float scale) {
    @autoreleasepool {
        if (!ns_view_ptr) return nullptr;
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) return nullptr;
        id<MTLCommandQueue> queue = [device newCommandQueue];
        if (!queue) return nullptr;

        NSError* err = nil;
        id<MTLLibrary> lib = [device newLibraryWithSource:kFarwingMetalShaders options:nil error:&err];
        if (!lib) {
            NSLog(@"Farwing Metal shader compile error: %@", err);
            return nullptr;
        }

        auto pipeline = [&](NSString* fragment, MTLPixelFormat format, bool overlay = false) {
            MTLRenderPipelineDescriptor* desc = [[MTLRenderPipelineDescriptor alloc] init];
            desc.vertexFunction = [lib newFunctionWithName:(overlay ? @"egui_vs" : @"video_vs")];
            desc.fragmentFunction = [lib newFunctionWithName:fragment];
            auto* target = desc.colorAttachments[0];
            target.pixelFormat = format;
            if (overlay) {
                target.blendingEnabled = YES;
                target.sourceRGBBlendFactor = MTLBlendFactorOne;
                target.destinationRGBBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
                target.sourceAlphaBlendFactor = MTLBlendFactorOne;
                target.destinationAlphaBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
            }
            NSError* error = nil;
            auto result = [device newRenderPipelineStateWithDescriptor:desc error:&error];
            if (!result) NSLog(@"Farwing %@ PSO error: %@", fragment, error);
            return result;
        };
        auto nv12 = pipeline(@"video_nv12_fs", MTLPixelFormatBGRA8Unorm);
        if (!nv12) return nullptr;
        Pipelines sdr, edr;
        auto build = [&](Pipelines& set, MTLPixelFormat format, NSString* hud) {
            set.p010 = pipeline(@"video_p010_fs", format);
            set.bgra = pipeline(@"video_bgra_fs", format);
            set.egui = pipeline(hud, format, true);
            return set.p010 && set.bgra && set.egui;
        };
        if (!build(sdr, MTLPixelFormatBGRA8Unorm, @"egui_fs") ||
            !build(edr, MTLPixelFormatRGBA16Float, @"egui_edr_fs")) return nullptr;

        MTLSamplerDescriptor* sdesc = [[MTLSamplerDescriptor alloc] init];
        sdesc.minFilter = MTLSamplerMinMagFilterLinear;
        sdesc.magFilter = MTLSamplerMinMagFilterLinear;
        sdesc.sAddressMode = MTLSamplerAddressModeClampToEdge;
        sdesc.tAddressMode = MTLSamplerAddressModeClampToEdge;
        id<MTLSamplerState> sampler = [device newSamplerStateWithDescriptor:sdesc];

        CVMetalTextureCacheRef cache = nullptr;
        if (CVMetalTextureCacheCreate(kCFAllocatorDefault, nullptr, device, nullptr, &cache) != kCVReturnSuccess) {
            return nullptr;
        }

        CAMetalLayer* layer = [CAMetalLayer layer];
        layer.device = device;
        layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
        const char* snap_env = getenv("FARWING_SNAPSHOT_PNG");
        bool snap_on = (snap_env && snap_env[0] != '\0');
        layer.framebufferOnly = !snap_on;
        layer.displaySyncEnabled = NO;
        layer.contentsScale = scale > 0.0f ? scale : 1.0f;
        layer.drawableSize = CGSizeMake(std::max<uint32_t>(1, width_px), std::max<uint32_t>(1, height_px));

        NSView* view = (__bridge NSView*)ns_view_ptr;
        [view setWantsLayer:YES];
        [view setLayer:layer];

        auto* mv = new FwMetalView();
        mv->device = device;
        mv->queue = queue;
        mv->layer = layer;
        mv->texture_cache = cache;
        mv->nv12 = nv12;
        mv->sdr = sdr;
        mv->edr = edr;
        mv->linear_sampler = sampler;
        mv->egui_textures = [NSMutableDictionary dictionary];
        mv->width_px = std::max<uint32_t>(1, width_px);
        mv->height_px = std::max<uint32_t>(1, height_px);
        mv->scale = scale > 0.0f ? scale : 1.0f;
        mv->snapshot_enabled = snap_on;
        return mv;
    }
}

void fw_metal_view_destroy(void* handle) {
    @autoreleasepool {
        delete static_cast<FwMetalView*>(handle);
    }
}

void fw_metal_view_resize(void* handle, uint32_t width_px, uint32_t height_px, float scale) {
    if (!handle) return;
    @autoreleasepool {
        auto* mv = static_cast<FwMetalView*>(handle);
        mv->width_px = std::max<uint32_t>(1, width_px);
        mv->height_px = std::max<uint32_t>(1, height_px);
        mv->scale = scale > 0.0f ? scale : 1.0f;
        mv->layer.contentsScale = mv->scale;
        mv->layer.drawableSize = CGSizeMake(mv->width_px, mv->height_px);
    }
}

void fw_metal_view_texture_set(
    void* handle,
    uint64_t tex_id,
    uint32_t width,
    uint32_t height,
    const uint8_t* rgba_ptr,
    bool is_partial,
    uint32_t x,
    uint32_t y
) {
    if (!handle || !rgba_ptr || width == 0 || height == 0) return;
    @autoreleasepool {
        auto* mv = static_cast<FwMetalView*>(handle);
        NSNumber* key = @(tex_id);
        id<MTLTexture> tex = mv->egui_textures[key];
        if (!is_partial || !tex || tex.width < x + width || tex.height < y + height) {
            MTLTextureDescriptor* desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                                                            width:width
                                                                                           height:height
                                                                                        mipmapped:NO];
            desc.usage = MTLTextureUsageShaderRead;
            desc.storageMode = MTLStorageModeShared;
            tex = [mv->device newTextureWithDescriptor:desc];
            if (!tex) return;
            mv->egui_textures[key] = tex;
            x = 0;
            y = 0;
        }
        MTLRegion region = MTLRegionMake2D(x, y, width, height);
        [tex replaceRegion:region mipmapLevel:0 withBytes:rgba_ptr bytesPerRow:width * 4];
    }
}

void fw_metal_view_texture_free(void* handle, uint64_t tex_id) {
    if (!handle) return;
    @autoreleasepool {
        auto* mv = static_cast<FwMetalView*>(handle);
        [mv->egui_textures removeObjectForKey:@(tex_id)];
    }
}

bool fw_metal_view_render(
    void* handle,
    void* cv_pixel_buffer_or_null,
    const float* video_rect_ndc,
    const FwEguiMeshC* meshes,
    size_t mesh_count
) {
    if (!handle) return false;
    @autoreleasepool {
        auto* mv = static_cast<FwMetalView*>(handle);
        auto pb = static_cast<CVPixelBufferRef>(cv_pixel_buffer_or_null);
        OSType format = pb ? CVPixelBufferGetPixelFormatType(pb) : 0;
        uint32_t transfer = 0;
        if (format == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange ||
            format == kCVPixelFormatType_32BGRA || format == kCVPixelFormatType_64RGBAHalf) {
            CFTypeRef tf = nullptr;
            if (@available(macOS 12.0, *)) {
                tf = CVBufferCopyAttachment(pb, kCVImageBufferTransferFunctionKey, nullptr);
            } else {
                tf = CVBufferGetAttachment(pb, kCVImageBufferTransferFunctionKey, nullptr);
                if (tf) CFRetain(tf);
            }
            if (tf && CFEqual(tf, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ)) transfer = 1;
            if (tf && CFEqual(tf, kCVImageBufferTransferFunction_ITU_R_2100_HLG)) transfer = 2;
            if (tf) CFRelease(tf);
        }
        const bool hdr = transfer != 0;
        if (hdr != mv->hdr) {
            mv->layer.pixelFormat = hdr ? MTLPixelFormatRGBA16Float : MTLPixelFormatBGRA8Unorm;
            mv->layer.wantsExtendedDynamicRangeContent = hdr;
            CGColorSpaceRef space = hdr ? CGColorSpaceCreateWithName(kCGColorSpaceExtendedLinearDisplayP3) : nullptr;
            mv->layer.colorspace = space;
            if (space) CGColorSpaceRelease(space);
            mv->hdr = hdr;
        }
        const Pipelines& pipelines = hdr ? mv->edr : mv->sdr;
        id<CAMetalDrawable> drawable = [mv->layer nextDrawable];
        if (!drawable) return false;

        MTLRenderPassDescriptor* pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = drawable.texture;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        pass.colorAttachments[0].clearColor = MTLClearColorMake(10.0 / 255.0, 11.0 / 255.0, 16.0 / 255.0, 1.0);

        id<MTLCommandBuffer> cmd = [mv->queue commandBuffer];
        if (!cmd) return false;
        id<MTLRenderCommandEncoder> enc = [cmd renderCommandEncoderWithDescriptor:pass];
        if (!enc) return false;

        MTLViewport viewport = {0.0, 0.0, static_cast<double>(mv->width_px), static_cast<double>(mv->height_px), 0.0, 1.0};
        [enc setViewport:viewport];

        // Planar video uses two views. Packed RGB uses one full-resolution view.
        CVMetalTextureRef cv_y = nullptr;
        CVMetalTextureRef cv_uv = nullptr;
        if (pb && video_rect_ndc) {
            bool packed = format == kCVPixelFormatType_32BGRA || format == kCVPixelFormatType_64RGBAHalf;
            bool p010 = format == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange;
            MTLPixelFormat first = p010 ? MTLPixelFormatR16Unorm : MTLPixelFormatR8Unorm;
            if (packed) {
                first = format == kCVPixelFormatType_32BGRA ? MTLPixelFormatBGRA8Unorm : MTLPixelFormatRGBA16Float;
            }
            CVMetalTextureCacheCreateTextureFromImage(
                kCFAllocatorDefault, mv->texture_cache, pb, nullptr, first,
                CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), 0, &cv_y);
            if (!packed) {
                CVMetalTextureCacheCreateTextureFromImage(
                    kCFAllocatorDefault, mv->texture_cache, pb, nullptr,
                    p010 ? MTLPixelFormatRG16Unorm : MTLPixelFormatRG8Unorm,
                    CVPixelBufferGetWidthOfPlane(pb, 1), CVPixelBufferGetHeightOfPlane(pb, 1), 1, &cv_uv);
            }
            id<MTLTexture> texY = cv_y ? CVMetalTextureGetTexture(cv_y) : nil;
            id<MTLTexture> texUV = cv_uv ? CVMetalTextureGetTexture(cv_uv) : nil;
            if (texY && (packed || texUV)) {
                [enc setRenderPipelineState:(packed ? pipelines.bgra : p010 ? pipelines.p010 : mv->nv12)];
                [enc setVertexBytes:video_rect_ndc length:sizeof(float) * 4 atIndex:0];
                [enc setFragmentTexture:texY atIndex:0];
                if (texUV) [enc setFragmentTexture:texUV atIndex:1];
                if (packed || p010) [enc setFragmentBytes:&transfer length:sizeof(transfer) atIndex:0];
                [enc setFragmentSamplerState:mv->linear_sampler atIndex:0];
                [enc drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:0 vertexCount:4];
            }
        }

        // 2) egui HUD overlay meshes
        if (meshes && mesh_count > 0) {
            float screen_points[2] = {
                static_cast<float>(mv->width_px) / mv->scale,
                static_cast<float>(mv->height_px) / mv->scale,
            };
            [enc setRenderPipelineState:pipelines.egui];
            [enc setVertexBytes:screen_points length:sizeof(screen_points) atIndex:1];
            [enc setFragmentSamplerState:mv->linear_sampler atIndex:0];

            for (size_t i = 0; i < mesh_count; ++i) {
                const FwEguiMeshC& m = meshes[i];
                if (!m.vertices || !m.indices || m.vertex_count == 0 || m.index_count == 0) {
                    continue;
                }
                if (m.clip_w == 0 || m.clip_h == 0) continue;
                uint32_t sx = std::min(m.clip_x, mv->width_px);
                uint32_t sy = std::min(m.clip_y, mv->height_px);
                uint32_t sw = std::min(m.clip_w, mv->width_px - sx);
                uint32_t sh = std::min(m.clip_h, mv->height_px - sy);
                if (sw == 0 || sh == 0) continue;

                id<MTLTexture> tex = mv->egui_textures[@(m.texture_id)];
                if (!tex) continue;

                MTLScissorRect scissor = {sx, sy, sw, sh};
                [enc setScissorRect:scissor];
                [enc setFragmentTexture:tex atIndex:0];

                id<MTLBuffer> vbuf = [mv->device newBufferWithBytes:m.vertices
                                                             length:m.vertex_count * sizeof(FwEguiVertexC)
                                                            options:MTLResourceStorageModeShared];
                id<MTLBuffer> ibuf = [mv->device newBufferWithBytes:m.indices
                                                             length:m.index_count * sizeof(uint32_t)
                                                            options:MTLResourceStorageModeShared];
                if (!vbuf || !ibuf) continue;
                [enc setVertexBuffer:vbuf offset:0 atIndex:0];
                [enc drawIndexedPrimitives:MTLPrimitiveTypeTriangle
                                indexCount:m.index_count
                                 indexType:MTLIndexTypeUInt32
                               indexBuffer:ibuf
                         indexBufferOffset:0];
            }
        }

        [enc endEncoding];
        const char* delay_env = getenv("FARWING_SNAPSHOT_DELAY_FRAMES");
        uint32_t delay_frames = (delay_env && delay_env[0] != '\0')
            ? static_cast<uint32_t>(std::max(1, atoi(delay_env)))
            : 15;
        const bool want_snap = mv->snapshot_enabled && !mv->snapshot_saved && !hdr &&
            ((pb != nullptr && ++mv->snapshot_frames >= delay_frames) || (pb == nullptr && mv->snapshot_frames > 0));
        id<MTLTexture> snap_tex = nil;
        if (want_snap) {
            MTLTextureDescriptor* desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                                            width:mv->width_px
                                                                                           height:mv->height_px
                                                                                        mipmapped:NO];
            desc.storageMode = MTLStorageModeShared;
            desc.usage = MTLTextureUsageShaderRead;
            snap_tex = [mv->device newTextureWithDescriptor:desc];
            if (snap_tex) {
                id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
                [blit copyFromTexture:drawable.texture
                          sourceSlice:0
                          sourceLevel:0
                         sourceOrigin:MTLOriginMake(0, 0, 0)
                           sourceSize:MTLSizeMake(mv->width_px, mv->height_px, 1)
                            toTexture:snap_tex
                     destinationSlice:0
                     destinationLevel:0
                    destinationOrigin:MTLOriginMake(0, 0, 0)];
                [blit endEncoding];
            }
        }
        [cmd presentDrawable:drawable];
        [cmd commit];
        if (snap_tex) {
            [cmd waitUntilCompleted];
            const char* snap_path = getenv("FARWING_SNAPSHOT_PNG");
            if (snap_path && snap_path[0] != '\0') {
                size_t bpr = static_cast<size_t>(mv->width_px) * 4;
                std::vector<uint8_t> bgra(bpr * mv->height_px);
                [snap_tex getBytes:bgra.data()
                       bytesPerRow:bpr
                        fromRegion:MTLRegionMake2D(0, 0, mv->width_px, mv->height_px)
                       mipmapLevel:0];
                // Convert BGRA -> RGBA for NSBitmapImageRep.
                for (size_t i = 0; i + 3 < bgra.size(); i += 4) {
                    std::swap(bgra[i], bgra[i + 2]);
                    bgra[i + 3] = 255;
                }
                unsigned char* planes[1] = { bgra.data() };
                NSBitmapImageRep* rep = [[NSBitmapImageRep alloc]
                    initWithBitmapDataPlanes:planes
                                  pixelsWide:mv->width_px
                                  pixelsHigh:mv->height_px
                               bitsPerSample:8
                             samplesPerPixel:4
                                    hasAlpha:YES
                                    isPlanar:NO
                              colorSpaceName:NSCalibratedRGBColorSpace
                                 bytesPerRow:bpr
                                bitsPerPixel:32];
                NSData* png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
                if (png) {
                    [png writeToFile:@(snap_path) atomically:YES];
                    mv->snapshot_saved = true;
                }
            }
        }

        if (cv_y) CFRelease(cv_y);
        if (cv_uv) CFRelease(cv_uv);
        CVMetalTextureCacheFlush(mv->texture_cache, 0);
        return true;
    }
}

} // extern "C"

// The winit event loop owns this target and all its AppKit calls on the main thread.
typedef void (*FWTrayCallback)(int, void *);

@interface FWTray : NSObject
@property(nonatomic, strong) NSStatusItem *item;
@property(nonatomic) FWTrayCallback callback;
@property(nonatomic) void *userData;
@end

@implementation FWTray
- (void)selected:(NSMenuItem *)sender {
    if (self.callback) self.callback((int)sender.tag, self.userData);
}

- (NSMenuItem *)add:(NSString *)title tag:(NSInteger)tag {
    NSMenuItem *entry = [self.item.menu addItemWithTitle:title
                                                 action:@selector(selected:)
                                          keyEquivalent:@""];
    entry.target = self;
    entry.tag = tag;
    return entry;
}
@end

extern "C" void *fw_macos_tray_create(FWTrayCallback callback, void *user_data) {
    if (![NSThread isMainThread]) return nullptr;
    FWTray *tray = [FWTray new];
    tray.callback = callback;
    tray.userData = user_data;
    tray.item = [[NSStatusBar systemStatusBar] statusItemWithLength:NSVariableStatusItemLength];
    if (!tray.item) return nullptr;
    tray.item.button.title = @"FW";
    tray.item.menu = [[NSMenu alloc] initWithTitle:@"Farwing"];
    return (__bridge_retained void *)tray;
}

extern "C" void fw_macos_tray_update(void *handle, const char *show_label, bool host_running,
                                     const char *host_toggle_label, const char *quit_label,
                                     const char *recent_labels_json_utf8) {
    FWTray *tray = (__bridge FWTray *)handle;
    NSMenu *menu = tray.item.menu;
    [menu removeAllItems];
    [tray add:@(show_label) tag:1];
    [menu addItem:[NSMenuItem separatorItem]];
    NSData *json = [@(recent_labels_json_utf8) dataUsingEncoding:NSUTF8StringEncoding];
    NSArray<NSString *> *labels = [NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
    for (NSUInteger i = 0; i < MIN(labels.count, 5u); ++i) {
        [tray add:labels[i] tag:100 + i];
    }
    if (labels.count) [menu addItem:[NSMenuItem separatorItem]];
    [tray add:@(host_toggle_label) tag:2].state = host_running ? NSControlStateValueOn : NSControlStateValueOff;
    [tray add:@(quit_label) tag:3];
}

extern "C" void fw_macos_tray_destroy(void *handle) {
    FWTray *tray = (__bridge_transfer FWTray *)handle;
    tray.callback = nullptr;
    tray.item.menu = nil;
    [[NSStatusBar systemStatusBar] removeStatusItem:tray.item];
}
