// Native macOS media, TCC permission, and clipboard bridge for Farwing.
// Compiled with -ObjC++ -std=c++17 -fobjc-arc.

#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <SystemConfiguration/SystemConfiguration.h>
#import <VideoToolbox/VideoToolbox.h>

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <set>
#include <vector>

namespace {

static const uint8_t kAnnexBStartCode[4] = {0x00, 0x00, 0x00, 0x01};

struct VtOutputSlot {
    std::vector<uint8_t> data;
    bool is_keyframe = false;
    bool has_output = false;
    OSStatus status = noErr;
    bool is_hevc = false;
};

static void append_parameter_sets(CMFormatDescriptionRef fmt, bool is_hevc, std::vector<uint8_t>& out) {
    if (!fmt) return;
    size_t count = 0;
    OSStatus st = is_hevc
        ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, 0, nullptr, nullptr, &count, nullptr)
        : CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 0, nullptr, nullptr, &count, nullptr);
    if (st != noErr || count == 0) return;
    for (size_t i = 0; i < count; ++i) {
        const uint8_t* ptr = nullptr;
        size_t len = 0;
        st = is_hevc
            ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, i, &ptr, &len, nullptr, nullptr)
            : CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, i, &ptr, &len, nullptr, nullptr);
        if (st == noErr && ptr && len > 0) {
            out.insert(out.end(), kAnnexBStartCode, kAnnexBStartCode + 4);
            out.insert(out.end(), ptr, ptr + len);
        }
    }
}

static bool sample_is_keyframe(CMSampleBufferRef sample) {
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sample, false);
    if (!attachments || CFArrayGetCount(attachments) == 0) return true;
    CFDictionaryRef dict = static_cast<CFDictionaryRef>(CFArrayGetValueAtIndex(attachments, 0));
    if (!dict) return true;
    CFBooleanRef not_sync = static_cast<CFBooleanRef>(CFDictionaryGetValue(dict, kCMSampleAttachmentKey_NotSync));
    if (!not_sync) return true;
    return !CFBooleanGetValue(not_sync);
}

static void vt_output_callback(
    void* output_callback_ref_con,
    void* source_frame_ref_con,
    OSStatus status,
    VTEncodeInfoFlags info_flags,
    CMSampleBufferRef sample_buffer
) {
    (void)output_callback_ref_con;
    auto* slot = static_cast<VtOutputSlot*>(source_frame_ref_con);
    if (!slot) return;
    slot->status = status;
    if (status != noErr || !sample_buffer || (info_flags & kVTEncodeInfo_FrameDropped)) {
        return;
    }
    if (!CMSampleBufferDataIsReady(sample_buffer)) {
        return;
    }

    const bool keyframe = sample_is_keyframe(sample_buffer);
    slot->is_keyframe = keyframe;
    slot->data.clear();

    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sample_buffer);
    int nal_header_len = 4;
    if (fmt) {
        if (slot->is_hevc) {
            CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, 0, nullptr, nullptr, nullptr, &nal_header_len);
        } else {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 0, nullptr, nullptr, nullptr, &nal_header_len);
        }
    }
    if (nal_header_len != 1 && nal_header_len != 2 && nal_header_len != 4) {
        nal_header_len = 4;
    }

    if (keyframe) {
        append_parameter_sets(fmt, slot->is_hevc, slot->data);
    }

    CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample_buffer);
    if (!block) return;

    size_t total_len = 0;
    char* data_ptr = nullptr;
    if (CMBlockBufferGetDataPointer(block, 0, nullptr, &total_len, &data_ptr) != kCMBlockBufferNoErr || !data_ptr) {
        return;
    }

    size_t offset = 0;
    const auto* bytes = reinterpret_cast<const uint8_t*>(data_ptr);
    while (offset + static_cast<size_t>(nal_header_len) <= total_len) {
        uint32_t nal_len = 0;
        for (int i = 0; i < nal_header_len; ++i) {
            nal_len = (nal_len << 8) | bytes[offset + i];
        }
        offset += static_cast<size_t>(nal_header_len);
        if (nal_len == 0 || offset + nal_len > total_len) {
            break;
        }
        slot->data.insert(slot->data.end(), kAnnexBStartCode, kAnnexBStartCode + 4);
        slot->data.insert(slot->data.end(), bytes + offset, bytes + offset + nal_len);
        offset += nal_len;
    }
    slot->has_output = !slot->data.empty();
}

struct FwVtEncoder {
    VTCompressionSessionRef session = nullptr;
    int32_t width = 0;
    int32_t height = 0;
    bool is_hevc = false;
    bool hardware_accelerated = false;
    VtOutputSlot slot;

    ~FwVtEncoder() {
        if (session) {
            VTCompressionSessionInvalidate(session);
            CFRelease(session);
            session = nullptr;
        }
    }
};

static void set_session_int(VTCompressionSessionRef s, CFStringRef key, int32_t value) {
    CFNumberRef num = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &value);
    if (num) {
        VTSessionSetProperty(s, key, num);
        CFRelease(num);
    }
}

static void apply_rate_properties(VTCompressionSessionRef s, uint32_t bitrate_bps, uint32_t fps) {
    const int32_t clamped_bps = static_cast<int32_t>(std::clamp<uint32_t>(bitrate_bps, 200000, 150000000));
    const int32_t clamped_fps = static_cast<int32_t>(std::clamp<uint32_t>(fps, 1, 240));
    set_session_int(s, kVTCompressionPropertyKey_AverageBitRate, clamped_bps);
    set_session_int(s, kVTCompressionPropertyKey_ExpectedFrameRate, clamped_fps);
    set_session_int(s, kVTCompressionPropertyKey_MaxKeyFrameInterval, clamped_fps * 4);
    set_session_int(s, kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, 4);

    // Peak cap (~1.5x average over 1 second) for WebRTC pacing stability.
    const int64_t bytes_per_sec = static_cast<int64_t>((static_cast<uint64_t>(clamped_bps) * 3) / 16);
    const double seconds = 1.0;
    CFNumberRef limit_bytes = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt64Type, &bytes_per_sec);
    CFNumberRef limit_secs = CFNumberCreate(kCFAllocatorDefault, kCFNumberFloat64Type, &seconds);
    if (limit_bytes && limit_secs) {
        const void* vals[2] = {limit_bytes, limit_secs};
        CFArrayRef limits = CFArrayCreate(kCFAllocatorDefault, vals, 2, &kCFTypeArrayCallBacks);
        if (limits) {
            VTSessionSetProperty(s, kVTCompressionPropertyKey_DataRateLimits, limits);
            CFRelease(limits);
        }
    }
    if (limit_bytes) CFRelease(limit_bytes);
    if (limit_secs) CFRelease(limit_secs);
}

static int32_t encode_cv_pixel_buffer_internal(
    FwVtEncoder* enc,
    CVPixelBufferRef pixel_buffer,
    int64_t pts_100ns,
    bool force_keyframe,
    uint8_t** out_ptr,
    size_t* out_len,
    bool* out_keyframe
) {
    if (!enc || !enc->session || !pixel_buffer || !out_ptr || !out_len || !out_keyframe) {
        return -1;
    }
    enc->slot.data.clear();
    enc->slot.is_keyframe = false;
    enc->slot.has_output = false;
    enc->slot.status = noErr;
    enc->slot.is_hevc = enc->is_hevc;

    CFDictionaryRef frame_props = nullptr;
    if (force_keyframe) {
        const void* keys[1] = {kVTEncodeFrameOptionKey_ForceKeyFrame};
        const void* vals[1] = {kCFBooleanTrue};
        frame_props = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys,
            vals,
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks
        );
    }

    const CMTime pts = CMTimeMake(pts_100ns, 10'000'000);
    VTEncodeInfoFlags info_flags = 0;
    OSStatus st = VTCompressionSessionEncodeFrame(
        enc->session,
        pixel_buffer,
        pts,
        kCMTimeInvalid,
        frame_props,
        &enc->slot,
        &info_flags
    );
    if (frame_props) {
        CFRelease(frame_props);
    }
    if (st != noErr) {
        return static_cast<int32_t>(st);
    }
    st = VTCompressionSessionCompleteFrames(enc->session, pts);
    if (st != noErr) {
        return static_cast<int32_t>(st);
    }
    if (enc->slot.status != noErr) {
        return static_cast<int32_t>(enc->slot.status);
    }
    if (!enc->slot.has_output) {
        *out_ptr = nullptr;
        *out_len = 0;
        *out_keyframe = false;
        return 0;
    }
    *out_ptr = enc->slot.data.data();
    *out_len = enc->slot.data.size();
    *out_keyframe = enc->slot.is_keyframe;
    return 0;
}

} // namespace

// ---------------------- ScreenCaptureKit delegate ----------------------

typedef void (*FwScVideoCallback)(
    void* ctx,
    void* cv_pixel_buffer_retained,
    int64_t pts_100ns,
    uint32_t width,
    uint32_t height
);

typedef void (*FwScAudioCallback)(
    void* ctx,
    const float* interleaved_stereo,
    size_t frame_count
);

@interface FwScDelegate : NSObject <SCStreamOutput, SCStreamDelegate> {
    VTPixelTransferSessionRef _transfer;
    CVPixelBufferPoolRef _pool;
}
@property (atomic) BOOL failed;
- (BOOL)prepareP010:(size_t)width height:(size_t)height;
@property (nonatomic, assign) FwScVideoCallback videoCb;
@property (nonatomic, assign) FwScAudioCallback audioCb;
@property (nonatomic, assign) void* userCtx;
@end

@implementation FwScDelegate

- (BOOL)prepareP010:(size_t)width height:(size_t)height {
    NSDictionary* attrs = @{
        (NSString*)kCVPixelBufferWidthKey: @(width),
        (NSString*)kCVPixelBufferHeightKey: @(height),
        (NSString*)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange),
        (NSString*)kCVPixelBufferIOSurfacePropertiesKey: @{},
    };
    return VTPixelTransferSessionCreate(nullptr, &_transfer) == noErr &&
        CVPixelBufferPoolCreate(nullptr, nullptr, (__bridge CFDictionaryRef)attrs, &_pool) == kCVReturnSuccess;
}

- (void)dealloc {
    if (_transfer) {
        VTPixelTransferSessionInvalidate(_transfer);
        CFRelease(_transfer);
    }
    if (_pool) CFRelease(_pool);
}

- (void)stream:(SCStream*)stream
didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
        ofType:(SCStreamOutputType)type {
    (void)stream;
    if (!CMSampleBufferIsValid(sampleBuffer)) return;

    if (type == SCStreamOutputTypeScreen) {
        if (!self.videoCb) return;
        CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
        if (attachments && CFArrayGetCount(attachments) > 0) {
            NSDictionary* dict = (__bridge NSDictionary*)CFArrayGetValueAtIndex(attachments, 0);
            NSNumber* status = dict[SCStreamFrameInfoStatus];
            if (status && status.integerValue != SCFrameStatusComplete) {
                return;
            }
        }
        CVImageBufferRef img = CMSampleBufferGetImageBuffer(sampleBuffer);
        if (!img) return;
        CMTime pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer);
        int64_t pts_100ns = CMTIME_IS_VALID(pts) ? static_cast<int64_t>(CMTimeGetSeconds(pts) * 10'000'000.0) : 0;
        uint32_t w = static_cast<uint32_t>(CVPixelBufferGetWidth(img));
        uint32_t h = static_cast<uint32_t>(CVPixelBufferGetHeight(img));
        // ScreenCaptureKit supports xf44 for HDR. Downsample chroma at 10 bits
        // into the P010 layout expected by the video pipeline.
        if (_transfer) {
            CVPixelBufferRef p010 = nullptr;
            if (CVPixelBufferGetPixelFormatType(img) != kCVPixelFormatType_444YpCbCr10BiPlanarFullRange ||
                CVPixelBufferPoolCreatePixelBuffer(nullptr, _pool, &p010) != kCVReturnSuccess ||
                VTPixelTransferSessionTransferImage(_transfer, img, p010) != noErr) {
                if (p010) CFRelease(p010);
                self.failed = YES;
                return;
            }
            CVBufferPropagateAttachments(img, p010);
            img = p010;
        } else {
            CFRetain(img);
        }
        self.videoCb(self.userCtx, (void*)img, pts_100ns, w, h);
    } else if (type == SCStreamOutputTypeAudio) {
        if (!self.audioCb) return;
        CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sampleBuffer);
        const AudioStreamBasicDescription* asbd = fmt ? CMAudioFormatDescriptionGetStreamBasicDescription(fmt) : nullptr;
        if (!asbd || asbd->mFormatID != kAudioFormatLinearPCM || !(asbd->mFormatFlags & kAudioFormatFlagIsFloat)) {
            return;
        }
        const CMItemCount num_frames = CMSampleBufferGetNumSamples(sampleBuffer);
        if (num_frames <= 0) return;

        size_t abl_size = 0;
        CMBlockBufferRef block_out = nullptr;
        CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sampleBuffer, &abl_size, nullptr, 0, nullptr, nullptr, 0, nullptr
        );
        if (abl_size == 0) return;
        std::vector<uint8_t> abl_storage(abl_size);
        auto* abl = reinterpret_cast<AudioBufferList*>(abl_storage.data());
        OSStatus st = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sampleBuffer,
            nullptr,
            abl,
            abl_size,
            kCFAllocatorDefault,
            kCFAllocatorDefault,
            kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            &block_out
        );
        if (st == noErr && abl->mNumberBuffers > 0) {
            std::vector<float> stereo(static_cast<size_t>(num_frames) * 2, 0.0f);
            if ((asbd->mFormatFlags & kAudioFormatFlagIsNonInterleaved) && abl->mNumberBuffers >= 2) {
                const auto* ch0 = static_cast<const float*>(abl->mBuffers[0].mData);
                const auto* ch1 = static_cast<const float*>(abl->mBuffers[1].mData);
                if (ch0 && ch1) {
                    for (CMItemCount i = 0; i < num_frames; ++i) {
                        stereo[i * 2] = ch0[i];
                        stereo[i * 2 + 1] = ch1[i];
                    }
                    self.audioCb(self.userCtx, stereo.data(), static_cast<size_t>(num_frames));
                }
            } else if (abl->mBuffers[0].mData) {
                const auto* src = static_cast<const float*>(abl->mBuffers[0].mData);
                const uint32_t ch = asbd->mChannelsPerFrame;
                if (ch == 2) {
                    self.audioCb(self.userCtx, src, static_cast<size_t>(num_frames));
                } else if (ch == 1) {
                    for (CMItemCount i = 0; i < num_frames; ++i) {
                        stereo[i * 2] = src[i];
                        stereo[i * 2 + 1] = src[i];
                    }
                    self.audioCb(self.userCtx, stereo.data(), static_cast<size_t>(num_frames));
                }
            }
        }
        if (block_out) {
            CFRelease(block_out);
        }
    }
}

- (void)stream:(SCStream*)stream didStopWithError:(NSError*)error {
    (void)stream;
    self.failed = YES;
}

@end

// ---- AVFoundation camera capture ----
// Keep only the newest frame. The delegate never calls back into Rust.
@interface FwCamera : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate> {
    CVPixelBufferRef _latest;
    CMTime _timestamp;
}
@property(nonatomic, strong) AVCaptureSession* session;
@property(nonatomic, strong) AVCaptureDevice* device;
@property(nonatomic, strong) NSCondition* condition;
- (CVPixelBufferRef)takeFrame:(uint32_t)timeout timestamp:(int64_t*)timestamp;
@end

@implementation FwCamera
- (void)captureOutput:(AVCaptureOutput*)output didOutputSampleBuffer:(CMSampleBufferRef)sample
       fromConnection:(AVCaptureConnection*)connection {
    CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sample);
    if (!image) return;
    [self.condition lock];
    if (_latest) CFRelease(_latest);
    _latest = CVPixelBufferRetain(image);
    _timestamp = CMSampleBufferGetPresentationTimeStamp(sample);
    [self.condition signal];
    [self.condition unlock];
}
- (CVPixelBufferRef)takeFrame:(uint32_t)timeout timestamp:(int64_t*)timestamp {
    [self.condition lock];
    if (!_latest && timeout) {
        [self.condition waitUntilDate:[NSDate dateWithTimeIntervalSinceNow:timeout / 1000.0]];
    }
    auto image = _latest;
    _latest = nullptr;
    if (image) *timestamp = CMTimeConvertScale(_timestamp, 10000000, kCMTimeRoundingMethod_Default).value;
    [self.condition unlock];
    return image;
}
- (void)dealloc {
    if (_latest) CFRelease(_latest);
}
@end

static CMTime fastestFrame(AVCaptureDeviceFormat* format) {
    CMTime duration = kCMTimeInvalid;
    for (AVFrameRateRange* range in format.videoSupportedFrameRateRanges) {
        CMTime candidate = range.minFrameDuration;
        if (CMTIME_IS_NUMERIC(candidate) && candidate.value > 0 && candidate.timescale > 0 &&
            candidate.value <= UINT32_MAX &&
            (!CMTIME_IS_VALID(duration) || CMTimeCompare(candidate, duration) < 0)) {
            duration = candidate;
        }
    }
    return duration;
}

static bool cameraAuthorized() {
    auto status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    if (status == AVAuthorizationStatusNotDetermined &&
        [NSBundle.mainBundle objectForInfoDictionaryKey:@"NSCameraUsageDescription"]) {
        // Only opening a user-selected camera may initiate a permission prompt.
        auto ready = dispatch_semaphore_create(0);
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL) {
            dispatch_semaphore_signal(ready);
        }];
        if (![NSThread isMainThread]) {
            dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 10LL * NSEC_PER_SEC));
        }
        status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    }
    return status == AVAuthorizationStatusAuthorized;
}

extern "C" void fw_macos_camera_list(void* ctx, void (*visit)(void*, const char*, const char*,
                                       uint32_t, uint32_t, uint32_t, uint32_t)) {
    @autoreleasepool {
        @try {
            auto status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
            if (status == AVAuthorizationStatusDenied || status == AVAuthorizationStatusRestricted) return;
            NSMutableArray* types = [NSMutableArray arrayWithObject:AVCaptureDeviceTypeBuiltInWideAngleCamera];
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 140000
            if (@available(macOS 14.0, *)) {
                [types addObject:AVCaptureDeviceTypeExternal];
                [types addObject:AVCaptureDeviceTypeContinuityCamera];
            } else
#endif
            {
                [types addObject:AVCaptureDeviceTypeExternalUnknown];
            }
            auto discovery = [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:types
                mediaType:AVMediaTypeVideo position:AVCaptureDevicePositionUnspecified];
            for (AVCaptureDevice* device in discovery.devices) {
                if (!device.uniqueID.length || !device.connected) continue;
                for (AVCaptureDeviceFormat* format in device.formats) {
                    if (![format.mediaType isEqual:AVMediaTypeVideo]) continue;
                    auto size = CMVideoFormatDescriptionGetDimensions(format.formatDescription);
                    auto duration = fastestFrame(format);
                    if (!CMTIME_IS_VALID(duration) || size.width <= 0 || size.height <= 0) continue;
                    visit(ctx, device.uniqueID.UTF8String, device.localizedName.UTF8String,
                          size.width, size.height, duration.timescale, (uint32_t)duration.value);
                }
            }
        } @catch (NSException*) { return; }
    }
}

// These macOS APIs expose locked/continuous modes, not manual lens, ISO or gain values.
extern "C" bool fw_macos_camera_control(const char* uid, uint32_t kind, bool write, bool* automatic) {
    @autoreleasepool {
        @try {
            if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo] != AVAuthorizationStatusAuthorized)
                return false;
            auto device = [AVCaptureDevice deviceWithUniqueID:[NSString stringWithUTF8String:uid]];
            if (!device || (write && ![device lockForConfiguration:nil])) return false;
            @try {
                switch (kind) {
                    case 0:
                        if (![device isFocusModeSupported:AVCaptureFocusModeLocked] ||
                            ![device isFocusModeSupported:AVCaptureFocusModeContinuousAutoFocus]) return false;
                        if (write) device.focusMode = *automatic ? AVCaptureFocusModeContinuousAutoFocus : AVCaptureFocusModeLocked;
                        *automatic = device.focusMode != AVCaptureFocusModeLocked;
                        break;
                    case 1:
                        if (![device isExposureModeSupported:AVCaptureExposureModeLocked] ||
                            ![device isExposureModeSupported:AVCaptureExposureModeContinuousAutoExposure]) return false;
                        if (write) device.exposureMode = *automatic ? AVCaptureExposureModeContinuousAutoExposure : AVCaptureExposureModeLocked;
                        *automatic = device.exposureMode != AVCaptureExposureModeLocked;
                        break;
                    case 2:
                        if (![device isWhiteBalanceModeSupported:AVCaptureWhiteBalanceModeLocked] ||
                            ![device isWhiteBalanceModeSupported:AVCaptureWhiteBalanceModeContinuousAutoWhiteBalance]) return false;
                        if (write) device.whiteBalanceMode = *automatic ? AVCaptureWhiteBalanceModeContinuousAutoWhiteBalance : AVCaptureWhiteBalanceModeLocked;
                        *automatic = device.whiteBalanceMode != AVCaptureWhiteBalanceModeLocked;
                        break;
                    default: return false;
                }
                return true;
            } @finally {
                if (write) [device unlockForConfiguration];
            }
        } @catch (NSException*) { return false; }
    }
}

extern "C" void* fw_macos_camera_open(const char* uid, uint32_t width, uint32_t height,
                                      int32_t numerator, uint32_t denominator, bool fullRange) {
    @autoreleasepool {
        @try {
            if (!cameraAuthorized()) return nullptr;
            auto device = [AVCaptureDevice deviceWithUniqueID:[NSString stringWithUTF8String:uid]];
            if (!device || !device.connected) return nullptr;
            CMTime duration = CMTimeMake(denominator, numerator);
            AVCaptureDeviceFormat* selected = nil;
            for (AVCaptureDeviceFormat* format in device.formats) {
                if (![format.mediaType isEqual:AVMediaTypeVideo]) continue;
                auto size = CMVideoFormatDescriptionGetDimensions(format.formatDescription);
                if (size.width == width && size.height == height && CMTimeCompare(fastestFrame(format), duration) == 0) {
                    selected = format;
                    break;
                }
            }
            if (!selected) return nullptr;
            auto input = [AVCaptureDeviceInput deviceInputWithDevice:device error:nil];
            auto output = [AVCaptureVideoDataOutput new];
            auto session = [AVCaptureSession new];
            if (!input || ![session canAddInput:input]) return nullptr;
            [session addInput:input];
            if (![session canAddOutput:output]) return nullptr;
            [session addOutput:output];
            if (![device lockForConfiguration:nil]) return nullptr;
            @try {
                device.activeFormat = selected;
                device.activeVideoMinFrameDuration = duration;
                device.activeVideoMaxFrameDuration = duration;
            } @finally {
                [device unlockForConfiguration];
            }
            auto pixel = fullRange ? kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
                                   : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
            output.videoSettings = @{(NSString*)kCVPixelBufferPixelFormatTypeKey: @(pixel)};
            output.alwaysDiscardsLateVideoFrames = YES;
            auto camera = [FwCamera new];
            camera.device = device;
            camera.session = session;
            camera.condition = [NSCondition new];
            [output setSampleBufferDelegate:camera queue:dispatch_queue_create("com.farwing.camera", DISPATCH_QUEUE_SERIAL)];
            [session startRunning];
            if (!session.running) {
                [output setSampleBufferDelegate:nil queue:nil];
                return nullptr;
            }
            return (__bridge_retained void*)camera;
        } @catch (NSException*) { return nullptr; }
    }
}

extern "C" void* fw_macos_camera_next(void* handle, uint32_t timeout, uint32_t* width,
                                      uint32_t* height, int64_t* timestamp, bool* available) {
    @autoreleasepool {
        FwCamera* camera = (__bridge FwCamera*)handle;
        *available = camera.device.connected && camera.session.running;
        if (!*available) return nullptr;
        auto image = [camera takeFrame:timeout timestamp:timestamp];
        if (!image) return nullptr;
        *width = (uint32_t)CVPixelBufferGetWidth(image);
        *height = (uint32_t)CVPixelBufferGetHeight(image);
        return image;
    }
}

extern "C" void fw_macos_camera_close(void* handle) {
    @autoreleasepool {
        FwCamera* camera = (__bridge_transfer FwCamera*)handle;
        [camera.session stopRunning];
        AVCaptureVideoDataOutput* output = (AVCaptureVideoDataOutput*)camera.session.outputs.firstObject;
        [output setSampleBufferDelegate:nil queue:nil];
    }
}

struct FwScCapture {
    SCStream* stream = nil;
    FwScDelegate* delegate = nil;
    dispatch_queue_t queue = nil;
};

extern "C" {

// The Rust worker owns both callback contexts until the source is detached.
int fw_macos_network_run(void* changes, void (*notify)(void*),
                         void* sender, void (*ready)(void*, CFRunLoopRef), bool local_source) {
    @autoreleasepool {
        struct Callback { void* changes; void (*notify)(void*); } callback{changes, notify};
        SCDynamicStoreContext context{0, &callback, nullptr, nullptr, nullptr};
        auto store = local_source ? nullptr : SCDynamicStoreCreate(nullptr, CFSTR("Farwing network watcher"),
            [](SCDynamicStoreRef, CFArrayRef, void* info) {
                auto* cb = static_cast<Callback*>(info);
                cb->notify(cb->changes);
            }, &context);
        if (!local_source && !store) return SCError();
        NSArray* keys = @[@"State:/Network/Global/IPv4", @"State:/Network/Global/IPv6",
                          @"State:/Network/Global/DNS"];
        NSArray* patterns = @[@"State:/Network/Interface/.*/IPv4", @"State:/Network/Interface/.*/IPv6",
                              @"State:/Network/Interface/.*/Link"];
        CFRunLoopSourceRef source = nullptr;
        if (local_source) {
            // Exercise the same lifecycle in tests without access to configd.
            CFRunLoopSourceContext local{};
            local.perform = [](void*) {};
            source = CFRunLoopSourceCreate(nullptr, 0, &local);
        } else if (SCDynamicStoreSetNotificationKeys(store, (__bridge CFArrayRef)keys, (__bridge CFArrayRef)patterns)) {
            source = SCDynamicStoreCreateRunLoopSource(nullptr, store, 0);
        }
        int status = source ? 0 : SCError();
        if (source) {
            auto loop = CFRunLoopGetCurrent();
            CFRunLoopAddSource(loop, source, kCFRunLoopDefaultMode);
            CFRetain(loop);
            ready(sender, loop);
            CFRunLoopRun();
            CFRunLoopRemoveSource(loop, source, kCFRunLoopDefaultMode);
            CFRunLoopSourceInvalidate(source);
            CFRelease(source);
        }
        if (store) CFRelease(store);
        return status;
    }
}

void fw_macos_network_stop(CFRunLoopRef loop) {
    // A synchronous stop could arrive between ready() and CFRunLoopRun().
    CFRunLoopPerformBlock(loop, kCFRunLoopDefaultMode, ^{ CFRunLoopStop(CFRunLoopGetCurrent()); });
    CFRunLoopWakeUp(loop);
    CFRelease(loop);
}

// ---- Physical displays ----

// The capture thread checks this every frame. Only the main queue touches NSScreen.
static std::mutex hdrMutex;
static std::set<uint32_t> hdrDisplays;

static void updateEDRDisplays() {
    std::set<uint32_t> displays;
    for (NSScreen* screen in NSScreen.screens) {
        NSNumber* number = screen.deviceDescription[@"NSScreenNumber"];
        if (number && screen.maximumPotentialExtendedDynamicRangeColorComponentValue > 1.0) {
            displays.insert(number.unsignedIntValue);
        }
    }
    std::lock_guard<std::mutex> lock(hdrMutex);
    hdrDisplays.swap(displays);
}

bool fw_macos_display_is_hdr(uint32_t display_id) {
    @autoreleasepool {
        static dispatch_once_t once;
        dispatch_once(&once, ^{
            auto initialize = ^{
                updateEDRDisplays();
                [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidChangeScreenParametersNotification
                    object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification*) {
                        updateEDRDisplays();
                    }];
            };
            if ([NSThread isMainThread]) {
                initialize();
            } else {
                // Bound the initial query if the host's main loop has not started yet.
                auto initial = dispatch_group_create();
                dispatch_group_async(initial, dispatch_get_main_queue(), initialize);
                dispatch_group_wait(initial, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC));
            }
        });
        std::lock_guard<std::mutex> lock(hdrMutex);
        return display_id ? hdrDisplays.count(display_id) != 0 : !hdrDisplays.empty();
    }
}

bool fw_macos_any_edr() {
    return fw_macos_display_is_hdr(0);
}

void fw_macos_display_modes(CGDirectDisplayID display, void* context,
                            void (*visit)(void*, CGDisplayModeRef)) {
    @autoreleasepool {
        NSDictionary* options = @{(__bridge NSString*)kCGDisplayShowDuplicateLowResolutionModes: @YES};
        auto modes = CGDisplayCopyAllDisplayModes(display, (__bridge CFDictionaryRef)options);
        if (!modes) return;
        for (CFIndex i = 0; i < CFArrayGetCount(modes); ++i) {
            auto mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
            if (CGDisplayModeIsUsableForDesktopGUI(mode) && CGDisplayModeGetWidth(mode) &&
                CGDisplayModeGetPixelWidth(mode) && CGDisplayModeGetPixelHeight(mode)) {
                visit(context, mode);
            }
        }
        CFRelease(modes);
    }
}

CGError fw_macos_display_apply(CGDirectDisplayID display, CGDisplayModeRef mode) {
    CGDisplayConfigRef config = nullptr;
    CGError status = CGBeginDisplayConfiguration(&config);
    if (status != kCGErrorSuccess) return status;
    status = CGConfigureDisplayWithDisplayMode(config, display, mode, nullptr);
    if (status != kCGErrorSuccess) {
        CGCancelDisplayConfiguration(config);
        return status;
    }
    return CGCompleteDisplayConfiguration(config, kCGConfigureForSession);
}

// ---- TCC permissions ----

bool fw_macos_screen_capture_preflight() {
    return CGPreflightScreenCaptureAccess();
}

bool fw_macos_screen_capture_request() {
    return CGRequestScreenCaptureAccess();
}

bool fw_macos_accessibility_trusted(bool prompt) {
    if (!prompt) {
        return AXIsProcessTrusted();
    }
    const void* keys[1] = {kAXTrustedCheckOptionPrompt};
    const void* vals[1] = {kCFBooleanTrue};
    CFDictionaryRef opts = CFDictionaryCreate(
        kCFAllocatorDefault,
        keys,
        vals,
        1,
        &kCFTypeDictionaryKeyCallBacks,
        &kCFTypeDictionaryValueCallBacks
    );
    bool trusted = AXIsProcessTrustedWithOptions(opts);
    if (opts) CFRelease(opts);
    return trusted;
}

// ---- VideoToolbox encoder ----

void* fw_vt_encoder_create(
    uint32_t width,
    uint32_t height,
    uint32_t codec_id,
    uint32_t fps,
    uint32_t bitrate_bps,
    bool* out_hardware
) {
    if (width == 0 || height == 0 || width > 16384 || height > 16384) {
        return nullptr;
    }
    const bool is_hevc = (codec_id == 1);
    const CMVideoCodecType codec_type = is_hevc ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264;

    CFMutableDictionaryRef spec = CFDictionaryCreateMutable(
        kCFAllocatorDefault,
        2,
        &kCFTypeDictionaryKeyCallBacks,
        &kCFTypeDictionaryValueCallBacks
    );
    if (spec) {
        CFDictionarySetValue(spec, kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder, kCFBooleanTrue);
        CFDictionarySetValue(spec, kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder, kCFBooleanTrue);
    }

    auto* enc = new FwVtEncoder();
    enc->width = static_cast<int32_t>(width);
    enc->height = static_cast<int32_t>(height);
    enc->is_hevc = is_hevc;

    OSStatus st = VTCompressionSessionCreate(
        kCFAllocatorDefault,
        enc->width,
        enc->height,
        codec_type,
        spec,
        nullptr,
        kCFAllocatorDefault,
        vt_output_callback,
        enc,
        &enc->session
    );
    if (st != noErr) {
        // Fallback: allow software VideoToolbox if hardware is unavailable (e.g. VM).
        if (spec) {
            CFDictionaryRemoveValue(spec, kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder);
        }
        st = VTCompressionSessionCreate(
            kCFAllocatorDefault,
            enc->width,
            enc->height,
            codec_type,
            spec,
            nullptr,
            kCFAllocatorDefault,
            vt_output_callback,
            enc,
            &enc->session
        );
    }
    if (spec) CFRelease(spec);

    if (st != noErr || !enc->session) {
        delete enc;
        return nullptr;
    }

    CFBooleanRef using_hw = nullptr;
    if (VTSessionCopyProperty(
            enc->session,
            kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
            kCFAllocatorDefault,
            &using_hw
        ) == noErr && using_hw) {
        enc->hardware_accelerated = CFBooleanGetValue(using_hw);
        CFRelease(using_hw);
    }
    if (out_hardware) {
        *out_hardware = enc->hardware_accelerated;
    }

    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    VTSessionSetProperty(
        enc->session,
        kVTCompressionPropertyKey_ProfileLevel,
        is_hevc ? kVTProfileLevel_HEVC_Main_AutoLevel : kVTProfileLevel_H264_High_AutoLevel
    );
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
    apply_rate_properties(enc->session, bitrate_bps, fps);

    st = VTCompressionSessionPrepareToEncodeFrames(enc->session);
    if (st != noErr) {
        delete enc;
        return nullptr;
    }
    return enc;
}

void fw_vt_encoder_reconfigure(void* handle, uint32_t bitrate_bps, uint32_t fps) {
    auto* enc = static_cast<FwVtEncoder*>(handle);
    if (!enc || !enc->session) return;
    apply_rate_properties(enc->session, bitrate_bps, fps);
}

int32_t fw_vt_encoder_encode_pixel_buffer(
    void* handle,
    void* cv_pixel_buffer,
    int64_t pts_100ns,
    bool force_keyframe,
    uint8_t** out_ptr,
    size_t* out_len,
    bool* out_keyframe
) {
    auto* enc = static_cast<FwVtEncoder*>(handle);
    return encode_cv_pixel_buffer_internal(
        enc,
        static_cast<CVPixelBufferRef>(cv_pixel_buffer),
        pts_100ns,
        force_keyframe,
        out_ptr,
        out_len,
        out_keyframe
    );
}

int32_t fw_vt_encoder_encode_bgra(
    void* handle,
    const uint8_t* bgra,
    size_t stride,
    uint32_t width,
    uint32_t height,
    int64_t pts_100ns,
    bool force_keyframe,
    uint8_t** out_ptr,
    size_t* out_len,
    bool* out_keyframe
) {
    auto* enc = static_cast<FwVtEncoder*>(handle);
    if (!enc || !bgra || stride < static_cast<size_t>(width) * 4) {
        return -1;
    }
    CVPixelBufferRef pb = nullptr;
    CVReturn cv = CVPixelBufferCreate(
        kCFAllocatorDefault,
        width,
        height,
        kCVPixelFormatType_32BGRA,
        nullptr,
        &pb
    );
    if (cv != kCVReturnSuccess || !pb) {
        return static_cast<int32_t>(cv);
    }
    CVPixelBufferLockBaseAddress(pb, 0);
    auto* dst = static_cast<uint8_t*>(CVPixelBufferGetBaseAddress(pb));
    const size_t dst_stride = CVPixelBufferGetBytesPerRow(pb);
    const size_t row_bytes = static_cast<size_t>(width) * 4;
    for (uint32_t y = 0; y < height; ++y) {
        std::memcpy(dst + y * dst_stride, bgra + y * stride, row_bytes);
    }
    CVPixelBufferUnlockBaseAddress(pb, 0);
    int32_t rc = encode_cv_pixel_buffer_internal(
        enc, pb, pts_100ns, force_keyframe, out_ptr, out_len, out_keyframe
    );
    CFRelease(pb);
    return rc;
}

void fw_vt_encoder_destroy(void* handle) {
    delete static_cast<FwVtEncoder*>(handle);
}

void fw_cv_pixel_buffer_release(void* cv_pixel_buffer) {
    if (cv_pixel_buffer) {
        CFRelease(static_cast<CFTypeRef>(cv_pixel_buffer));
    }
}

// ---- ScreenCaptureKit capture ----

void* fw_sc_capture_start(
    uint32_t display_id,
    uint32_t width,
    uint32_t height,
    uint32_t fps,
    bool show_cursor,
    bool capture_audio,
    uint32_t format,
    FwScVideoCallback video_cb,
    FwScAudioCallback audio_cb,
    void* user_ctx
) {
    @autoreleasepool {
        __block SCShareableContent* shareable = nil;
        __block NSError* fetch_err = nil;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                   onScreenWindowsOnly:YES
                                                     completionHandler:^(SCShareableContent* content, NSError* error) {
            shareable = content;
            fetch_err = error;
            dispatch_semaphore_signal(sem);
        }];
        if (dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 5LL * NSEC_PER_SEC)) != 0 || fetch_err || !shareable) {
            return nullptr;
        }
        SCDisplay* target = nil;
        for (SCDisplay* d in shareable.displays) {
            if (d.displayID == display_id) {
                target = d;
                break;
            }
        }
        if (!target) {
            return nullptr;
        }

        SCContentFilter* filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:@[]];
        FwScDelegate* delegate = [[FwScDelegate alloc] init];
        const size_t resolved_w = width > 0 ? width : static_cast<size_t>(target.width);
        const size_t resolved_h = height > 0 ? height : static_cast<size_t>(target.height);
        SCStreamConfiguration* cfg;
        if (format == 1) {
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 150000 && defined(__arm64__)
            if (@available(macOS 15.0, *)) {
                cfg = [SCStreamConfiguration streamConfigurationWithPreset:SCStreamConfigurationPresetCaptureHDRStreamCanonicalDisplay];
                cfg.captureDynamicRange = SCCaptureDynamicRangeHDRCanonicalDisplay;
                cfg.pixelFormat = kCVPixelFormatType_444YpCbCr10BiPlanarFullRange;
                if (![delegate prepareP010:resolved_w height:resolved_h]) return nullptr;
            } else {
                return nullptr;
            }
#else
            return nullptr;
#endif
        } else {
            cfg = [[SCStreamConfiguration alloc] init];
            cfg.pixelFormat = format == 2 ? kCVPixelFormatType_32BGRA : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
        }
        cfg.width = resolved_w;
        cfg.height = resolved_h;
        cfg.minimumFrameInterval = CMTimeMake(1, static_cast<int32_t>(std::clamp<uint32_t>(fps, 1, 144)));
        cfg.showsCursor = show_cursor;
        cfg.queueDepth = 3;
        cfg.capturesAudio = capture_audio;
        if (capture_audio) {
            cfg.sampleRate = 48000;
            cfg.channelCount = 2;
        }

        delegate.videoCb = video_cb;
        delegate.audioCb = audio_cb;
        delegate.userCtx = user_ctx;

        dispatch_queue_attr_t attr = dispatch_queue_attr_make_with_qos_class(
            DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0
        );
        dispatch_queue_t queue = dispatch_queue_create("com.farwing.screencapture", attr);
        SCStream* stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:delegate];
        NSError* add_err = nil;
        if (![stream addStreamOutput:delegate type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&add_err]) {
            return nullptr;
        }
        if (capture_audio) {
            [stream addStreamOutput:delegate type:SCStreamOutputTypeAudio sampleHandlerQueue:queue error:&add_err];
        }

        __block NSError* start_err = nil;
        dispatch_semaphore_t start_sem = dispatch_semaphore_create(0);
        [stream startCaptureWithCompletionHandler:^(NSError* error) {
            start_err = error;
            dispatch_semaphore_signal(start_sem);
        }];
        if (dispatch_semaphore_wait(start_sem, dispatch_time(DISPATCH_TIME_NOW, 5LL * NSEC_PER_SEC)) != 0 || start_err) {
            dispatch_sync(queue, ^{ delegate.videoCb = nullptr; delegate.audioCb = nullptr; });
            [stream stopCaptureWithCompletionHandler:nil];
            return nullptr;
        }

        auto* cap = new FwScCapture();
        cap->stream = stream;
        cap->delegate = delegate;
        cap->queue = queue;
        return cap;
    }
}

bool fw_sc_capture_failed(void* handle) {
    return static_cast<FwScCapture*>(handle)->delegate.failed;
}

void fw_sc_capture_stop_and_destroy(void* handle) {
    auto* cap = static_cast<FwScCapture*>(handle);
    if (!cap) return;
    @autoreleasepool {
        if (cap->stream) {
            // Drain in-flight callbacks and detach Rust even if stop times out.
            dispatch_sync(cap->queue, ^{
                cap->delegate.videoCb = nullptr;
                cap->delegate.audioCb = nullptr;
            });
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            [cap->stream stopCaptureWithCompletionHandler:^(NSError* error) {
                (void)error;
                dispatch_semaphore_signal(sem);
            }];
            dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 3LL * NSEC_PER_SEC));
            cap->stream = nil;
        }
        cap->delegate = nil;
        cap->queue = nil;
    }
    delete cap;
}

// ---- NSPasteboard clipboard ----

int64_t fw_macos_clipboard_change_count() {
    @autoreleasepool {
        return static_cast<int64_t>([[NSPasteboard generalPasteboard] changeCount]);
    }
}

static bool copy_clipboard_data(NSData* data, uint8_t** out_ptr, size_t* out_len) {
    if (!out_ptr || !out_len) return false;
    *out_ptr = nullptr;
    *out_len = 0;
    if (!data.length || data.length > 128 * 1024 * 1024) return false;
    auto* copy = static_cast<uint8_t*>(std::malloc(data.length));
    if (!copy) return false;
    std::memcpy(copy, data.bytes, data.length);
    *out_ptr = copy;
    *out_len = data.length;
    return true;
}

bool fw_macos_clipboard_read_text(uint8_t** out_ptr, size_t* out_len) {
    @autoreleasepool {
        NSString* text = [[NSPasteboard generalPasteboard] stringForType:NSPasteboardTypeString];
        return copy_clipboard_data([text dataUsingEncoding:NSUTF8StringEncoding], out_ptr, out_len);
    }
}

bool fw_macos_clipboard_read_image_png(uint8_t** out_ptr, size_t* out_len) {
    @autoreleasepool {
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        NSData* png = [pb dataForType:NSPasteboardTypePNG];
        if (!png.length) {
            NSData* tiff = [pb dataForType:NSPasteboardTypeTIFF];
            if (tiff.length) {
                NSBitmapImageRep* bitmap = [[NSBitmapImageRep alloc] initWithData:tiff];
                png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            }
        }
        return copy_clipboard_data(png, out_ptr, out_len);
    }
}

bool fw_macos_clipboard_write_image_png(const uint8_t* ptr, size_t len) {
    if (!ptr || !len) return false;
    @autoreleasepool {
        NSData* png = [NSData dataWithBytes:ptr length:len];
        NSBitmapImageRep* bitmap = [[NSBitmapImageRep alloc] initWithData:png];
        NSData* tiff = [bitmap TIFFRepresentation];
        NSPasteboardItem* item = [[NSPasteboardItem alloc] init];
        if (!tiff || ![item setData:png forType:NSPasteboardTypePNG] ||
            ![item setData:tiff forType:NSPasteboardTypeTIFF]) return false;
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb writeObjects:@[item]];
    }
}

bool fw_macos_clipboard_read_file_urls(uint8_t** out_ptr, size_t* out_len) {
    @autoreleasepool {
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        NSArray* urls = [pb readObjectsForClasses:@[[NSURL class]]
                                          options:@{NSPasteboardURLReadingFileURLsOnlyKey: @YES}];
        NSMutableArray<NSString*>* paths = [NSMutableArray array];
        for (NSURL* url in urls) {
            NSString* path = url.path;
            if (!url.isFileURL || !path.isAbsolutePath ||
                [path rangeOfCharacterFromSet:NSCharacterSet.newlineCharacterSet].location != NSNotFound)
                return false;
            [paths addObject:path];
        }
        NSString* list = [paths componentsJoinedByString:@"\n"];
        return copy_clipboard_data([list dataUsingEncoding:NSUTF8StringEncoding], out_ptr, out_len);
    }
}

bool fw_macos_clipboard_write_file_urls(const uint8_t* ptr, size_t len) {
    if (!ptr || !len) return false;
    @autoreleasepool {
        NSString* list = [[NSString alloc] initWithBytes:ptr length:len encoding:NSUTF8StringEncoding];
        NSMutableArray<NSURL*>* urls = [NSMutableArray array];
        for (NSString* path in [list componentsSeparatedByString:@"\n"]) {
            if (!path.isAbsolutePath) return false;
            [urls addObject:[NSURL fileURLWithPath:path]];
        }
        if (!urls.count) return false;
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb writeObjects:urls];
    }
}

bool fw_macos_clipboard_write_text(const uint8_t* ptr, size_t len) {
    if (!ptr && len > 0) return false;
    @autoreleasepool {
        NSString* text = [[NSString alloc] initWithBytes:ptr length:len encoding:NSUTF8StringEncoding];
        if (!text) return false;
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb setString:text forType:NSPasteboardTypeString];
    }
}

void fw_macos_free_buffer(uint8_t* ptr) {
    std::free(ptr);
}

void* fw_cv_pixel_buffer_retain(void* cv_pixel_buffer) {
    if (!cv_pixel_buffer) return nullptr;
    CFRetain(cv_pixel_buffer);
    return cv_pixel_buffer;
}

int fw_macos_session_locked() {
    @autoreleasepool {
        CFDictionaryRef dict = CGSessionCopyCurrentDictionary();
        if (!dict) return -1;
        int result = 0;
        CFTypeRef val = CFDictionaryGetValue(dict, CFSTR("CGSSessionScreenIsLocked"));
        if (val && CFGetTypeID(val) == CFBooleanGetTypeID()) {
            result = CFBooleanGetValue(static_cast<CFBooleanRef>(val)) ? 1 : 0;
        }
        CFRelease(dict);
        return result;
    }
}

} // extern "C"
