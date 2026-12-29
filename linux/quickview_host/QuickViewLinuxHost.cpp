#include <arpa/inet.h>
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <signal.h>
#include <sys/select.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_set>
#include <vector>

namespace {

// ---------------------------------------------------------------------------
// Minimal X11 / XShm / XDamage / XFixes / XTest / FFmpeg ABI declarations
// Loaded dynamically via dlopen so zero -dev packages are required.
// ---------------------------------------------------------------------------
struct Display;
struct Visual;
struct GC;
using Window = unsigned long;
using Drawable = unsigned long;
using Colormap = unsigned long;
using KeySym = unsigned long;
using KeyCode = unsigned char;
using Atom = unsigned long;
using Damage = unsigned long;
using ShmSeg = unsigned long;
using Bool = int;
using Status = int;

struct XImage {
    int width, height;
    int xoffset;
    int format;
    char *data;
    int byte_order;
    int bitmap_unit;
    int bitmap_bit_order;
    int bitmap_pad;
    int depth;
    int bytes_per_line;
    int bits_per_pixel;
    unsigned long red_mask;
    unsigned long green_mask;
    unsigned long blue_mask;
    char *obdata;
};

struct XShmSegmentInfo {
    ShmSeg shmseg;
    int shmid;
    char *shmaddr;
    Bool readOnly;
};

struct XFixesCursorImage {
    short x;
    short y;
    unsigned short width;
    unsigned short height;
    unsigned short xhot;
    unsigned short yhot;
    unsigned long cursor_serial;
    unsigned long *pixels;
    Atom atom;
    const char *name;
};

union XEvent {
    int type;
    long pad[24];
};

static constexpr int ZPixmap = 2;
static constexpr int XDamageReportNonEmpty = 3;
static constexpr unsigned long AllPlanes = ~0UL;

struct X11Api {
    void *hX11 = nullptr;
    void *hXext = nullptr;
    void *hXdamage = nullptr;
    void *hXfixes = nullptr;
    void *hXtst = nullptr;

    Status (*XInitThreads)() = nullptr;
    Display *(*XOpenDisplay)(const char *) = nullptr;
    int (*XCloseDisplay)(Display *) = nullptr;
    int (*XDefaultScreen)(Display *) = nullptr;
    Window (*XRootWindow)(Display *, int) = nullptr;
    int (*XDisplayWidth)(Display *, int) = nullptr;
    int (*XDisplayHeight)(Display *, int) = nullptr;
    Visual *(*XDefaultVisual)(Display *, int) = nullptr;
    int (*XDefaultDepth)(Display *, int) = nullptr;
    XImage *(*XGetImage)(Display *, Drawable, int, int, unsigned int, unsigned int, unsigned long, int) = nullptr;
    int (*XDestroyImage)(XImage *) = nullptr;
    int (*XFlush)(Display *) = nullptr;
    int (*XSync)(Display *, Bool) = nullptr;
    int (*XPending)(Display *) = nullptr;
    int (*XNextEvent)(Display *, XEvent *) = nullptr;
    KeyCode (*XKeysymToKeycode)(Display *, KeySym) = nullptr;
    KeySym (*XStringToKeysym)(const char *) = nullptr;
    int (*XFree)(void *) = nullptr;
    int (*XSetErrorHandler)(int (*)(Display *, void *)) = nullptr;

    Bool (*XShmQueryExtension)(Display *) = nullptr;
    XImage *(*XShmCreateImage)(Display *, Visual *, unsigned int, int, char *, XShmSegmentInfo *, unsigned int, unsigned int) = nullptr;
    Bool (*XShmAttach)(Display *, XShmSegmentInfo *) = nullptr;
    Bool (*XShmDetach)(Display *, XShmSegmentInfo *) = nullptr;
    Bool (*XShmGetImage)(Display *, Drawable, XImage *, int, int, unsigned long) = nullptr;

    Bool (*XDamageQueryExtension)(Display *, int *, int *) = nullptr;
    Damage (*XDamageCreate)(Display *, Drawable, int) = nullptr;
    void (*XDamageDestroy)(Display *, Damage) = nullptr;
    void (*XDamageSubtract)(Display *, Damage, unsigned long, unsigned long) = nullptr;

    Bool (*XFixesQueryExtension)(Display *, int *, int *) = nullptr;
    XFixesCursorImage *(*XFixesGetCursorImage)(Display *) = nullptr;

    Bool (*XTestQueryExtension)(Display *, int *, int *, int *, int *) = nullptr;
    int (*XTestFakeMotionEvent)(Display *, int, int, int, unsigned long) = nullptr;
    int (*XTestFakeButtonEvent)(Display *, unsigned int, Bool, unsigned long) = nullptr;
    int (*XTestFakeKeyEvent)(Display *, unsigned int, Bool, unsigned long) = nullptr;

    bool load() {
        hX11 = dlopen("libX11.so.6", RTLD_LAZY);
        hXext = dlopen("libXext.so.6", RTLD_LAZY);
        hXdamage = dlopen("libXdamage.so.1", RTLD_LAZY);
        hXfixes = dlopen("libXfixes.so.3", RTLD_LAZY);
        hXtst = dlopen("libXtst.so.6", RTLD_LAZY);
        if (!hX11 || !hXtst) {
            fprintf(stderr, "QuickViewLinuxHost: failed to load libX11 or libXtst\n");
            return false;
        }
        auto sym = [](void *h, const char *n, auto &fn) -> bool {
            if (!h) return false;
            fn = reinterpret_cast<std::decay_t<decltype(fn)>>(dlsym(h, n));
            return fn != nullptr;
        };
        bool ok = true;
        ok &= sym(hX11, "XInitThreads", XInitThreads);
        ok &= sym(hX11, "XOpenDisplay", XOpenDisplay);
        ok &= sym(hX11, "XCloseDisplay", XCloseDisplay);
        ok &= sym(hX11, "XDefaultScreen", XDefaultScreen);
        ok &= sym(hX11, "XRootWindow", XRootWindow);
        ok &= sym(hX11, "XDisplayWidth", XDisplayWidth);
        ok &= sym(hX11, "XDisplayHeight", XDisplayHeight);
        ok &= sym(hX11, "XDefaultVisual", XDefaultVisual);
        ok &= sym(hX11, "XDefaultDepth", XDefaultDepth);
        ok &= sym(hX11, "XGetImage", XGetImage);
        ok &= sym(hX11, "XDestroyImage", XDestroyImage);
        ok &= sym(hX11, "XFlush", XFlush);
        ok &= sym(hX11, "XSync", XSync);
        ok &= sym(hX11, "XPending", XPending);
        ok &= sym(hX11, "XNextEvent", XNextEvent);
        ok &= sym(hX11, "XKeysymToKeycode", XKeysymToKeycode);
        ok &= sym(hX11, "XStringToKeysym", XStringToKeysym);
        ok &= sym(hX11, "XFree", XFree);
        sym(hX11, "XSetErrorHandler", XSetErrorHandler);

        sym(hXext, "XShmQueryExtension", XShmQueryExtension);
        sym(hXext, "XShmCreateImage", XShmCreateImage);
        sym(hXext, "XShmAttach", XShmAttach);
        sym(hXext, "XShmDetach", XShmDetach);
        sym(hXext, "XShmGetImage", XShmGetImage);

        sym(hXdamage, "XDamageQueryExtension", XDamageQueryExtension);
        sym(hXdamage, "XDamageCreate", XDamageCreate);
        sym(hXdamage, "XDamageDestroy", XDamageDestroy);
        sym(hXdamage, "XDamageSubtract", XDamageSubtract);

        sym(hXfixes, "XFixesQueryExtension", XFixesQueryExtension);
        sym(hXfixes, "XFixesGetCursorImage", XFixesGetCursorImage);

        ok &= sym(hXtst, "XTestQueryExtension", XTestQueryExtension);
        ok &= sym(hXtst, "XTestFakeMotionEvent", XTestFakeMotionEvent);
        ok &= sym(hXtst, "XTestFakeButtonEvent", XTestFakeButtonEvent);
        ok &= sym(hXtst, "XTestFakeKeyEvent", XTestFakeKeyEvent);
        return ok;
    }
};

struct AvApi {
    void *hAvcodec = nullptr;
    void *hAvutil = nullptr;
    void *hSwscale = nullptr;

    void *(*avcodec_find_encoder_by_name)(const char *) = nullptr;
    void *(*avcodec_alloc_context3)(const void *) = nullptr;
    int (*avcodec_open2)(void *, const void *, void **) = nullptr;
    int (*avcodec_send_frame)(void *, const void *) = nullptr;
    int (*avcodec_receive_packet)(void *, void *) = nullptr;
    void *(*av_packet_alloc)() = nullptr;
    void (*av_packet_unref)(void *) = nullptr;
    void (*av_packet_free)(void **) = nullptr;
    void (*avcodec_free_context)(void **) = nullptr;

    void *(*av_frame_alloc)() = nullptr;
    int (*av_frame_get_buffer)(void *, int) = nullptr;
    int (*av_frame_make_writable)(void *) = nullptr;
    void (*av_frame_free)(void **) = nullptr;
    int (*av_opt_set)(void *, const char *, const char *, int) = nullptr;
    int (*av_opt_set_int)(void *, const char *, int64_t, int) = nullptr;
    int (*av_opt_set_image_size)(void *, const char *, int, int, int) = nullptr;

    void *(*sws_getContext)(int, int, int, int, int, int, int, void *, void *, const double *) = nullptr;
    int (*sws_scale)(void *, const uint8_t *const *, const int *, int, int, uint8_t *const *, const int *) = nullptr;
    void (*sws_freeContext)(void *) = nullptr;

    static void *openAny(std::initializer_list<const char *> names) {
        for (const char *n : names) {
            if (void *h = dlopen(n, RTLD_LAZY)) return h;
        }
        return nullptr;
    }

    bool load() {
        hAvcodec = openAny({"libavcodec.so.58", "libavcodec.so.60", "libavcodec.so.61", "libavcodec.so"});
        hAvutil = openAny({"libavutil.so.56", "libavutil.so.58", "libavutil.so.59", "libavutil.so"});
        hSwscale = openAny({"libswscale.so.5", "libswscale.so.7", "libswscale.so.8", "libswscale.so"});
        if (!hAvcodec || !hAvutil || !hSwscale) {
            fprintf(stderr, "QuickViewLinuxHost: failed to load FFmpeg libs (avc=%p avu=%p sws=%p)\n",
                    hAvcodec, hAvutil, hSwscale);
            return false;
        }
        auto sym = [](void *h, const char *n, auto &fn) -> bool {
            fn = reinterpret_cast<std::decay_t<decltype(fn)>>(dlsym(h, n));
            return fn != nullptr;
        };
        bool ok = true;
        ok &= sym(hAvcodec, "avcodec_find_encoder_by_name", avcodec_find_encoder_by_name);
        ok &= sym(hAvcodec, "avcodec_alloc_context3", avcodec_alloc_context3);
        ok &= sym(hAvcodec, "avcodec_open2", avcodec_open2);
        ok &= sym(hAvcodec, "avcodec_send_frame", avcodec_send_frame);
        ok &= sym(hAvcodec, "avcodec_receive_packet", avcodec_receive_packet);
        ok &= sym(hAvcodec, "av_packet_alloc", av_packet_alloc);
        ok &= sym(hAvcodec, "av_packet_unref", av_packet_unref);
        ok &= sym(hAvcodec, "av_packet_free", av_packet_free);
        ok &= sym(hAvcodec, "avcodec_free_context", avcodec_free_context);

        ok &= sym(hAvutil, "av_frame_alloc", av_frame_alloc);
        ok &= sym(hAvutil, "av_frame_get_buffer", av_frame_get_buffer);
        ok &= sym(hAvutil, "av_frame_make_writable", av_frame_make_writable);
        ok &= sym(hAvutil, "av_frame_free", av_frame_free);
        ok &= sym(hAvutil, "av_opt_set", av_opt_set);
        ok &= sym(hAvutil, "av_opt_set_int", av_opt_set_int);
        ok &= sym(hAvutil, "av_opt_set_image_size", av_opt_set_image_size);

        ok &= sym(hSwscale, "sws_getContext", sws_getContext);
        ok &= sym(hSwscale, "sws_scale", sws_scale);
        ok &= sym(hSwscale, "sws_freeContext", sws_freeContext);
        return ok;
    }
};

static int x11ErrorHandler(Display *, void *) {
    return 0;
}

static std::atomic<bool> g_stopping{false};
static int g_clientSock = -1;
static std::mutex g_sendLock;

static uint64_t nowUs() {
    using namespace std::chrono;
    return uint64_t(duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count());
}

static std::string makeToken32() {
    static const char kHex[] = "0123456789abcdef";
    uint8_t raw[16]{};
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd >= 0) {
        ssize_t n = read(fd, raw, sizeof(raw));
        close(fd);
        if (n != 16) {
            for (int i = 0; i < 16; ++i) raw[i] = uint8_t(rand() & 0xFF);
        }
    }
    std::string tok;
    tok.reserve(32);
    for (uint8_t b : raw) {
        tok.push_back(kHex[(b >> 4) & 0xF]);
        tok.push_back(kHex[b & 0xF]);
    }
    return tok;
}

static bool sendAll(const void *data, size_t len) {
    std::lock_guard<std::mutex> guard(g_sendLock);
    const uint8_t *p = static_cast<const uint8_t *>(data);
    while (len > 0 && !g_stopping.load(std::memory_order_relaxed)) {
        ssize_t sent = send(g_clientSock, p, len, MSG_NOSIGNAL);
        if (sent <= 0) {
            if (sent < 0 && errno == EINTR) continue;
            return false;
        }
        p += sent;
        len -= size_t(sent);
    }
    return len == 0;
}

static bool sendFramed(uint32_t flag, uint32_t seq, uint64_t tsUs, const void *payload, size_t len) {
    std::vector<uint8_t> pkt(16 + len);
    uint32_t h[4] = {
        htonl(flag | uint32_t(len)),
        htonl(seq),
        htonl(uint32_t(tsUs >> 32)),
        htonl(uint32_t(tsUs & 0xFFFFFFFFULL)),
    };
    std::memcpy(pkt.data(), h, 16);
    if (len) std::memcpy(pkt.data() + 16, payload, len);
    return sendAll(pkt.data(), pkt.size());
}

// ---------------------------------------------------------------------------
// Auto-detect X11 DISPLAY / XAUTHORITY from active user processes if unset
// ---------------------------------------------------------------------------
static void detectX11Env(std::string &dispOut, std::string &xauthOut) {
    if (const char *d = getenv("DISPLAY"); d && *d) dispOut = d;
    if (const char *x = getenv("XAUTHORITY"); x && *x) xauthOut = x;
    if (!dispOut.empty() && !xauthOut.empty()) return;

    DIR *proc = opendir("/proc");
    if (!proc) return;
    uid_t myUid = getuid();
    int bestRank = 99;
    std::string bestDisp = dispOut, bestXauth = xauthOut;

    while (struct dirent *ent = readdir(proc)) {
        if (ent->d_name[0] < '0' || ent->d_name[0] > '9') continue;
        std::string pidDir = std::string("/proc/") + ent->d_name;
        struct stat st{};
        if (stat(pidDir.c_str(), &st) != 0 || st.st_uid != myUid) continue;

        std::ifstream commFile(pidDir + "/comm");
        std::string comm;
        std::getline(commFile, comm);
        int rank = 50;
        if (comm == "gnome-shell") rank = 1;
        else if (comm == "Xorg" || comm == "Xorg.bin") rank = 2;
        else if (comm == "xfce4-session" || comm == "kwin_x11" || comm == "mate-session" || comm == "cinnamon") rank = 3;
        else continue;

        std::ifstream envFile(pidDir + "/environ", std::ios::binary);
        if (!envFile) continue;
        std::string raw((std::istreambuf_iterator<char>(envFile)), std::istreambuf_iterator<char>());
        std::string d, x;
        size_t pos = 0;
        while (pos < raw.size()) {
            size_t end = raw.find('\0', pos);
            if (end == std::string::npos) end = raw.size();
            std::string item = raw.substr(pos, end - pos);
            if (item.rfind("DISPLAY=", 0) == 0) d = item.substr(8);
            else if (item.rfind("XAUTHORITY=", 0) == 0) x = item.substr(11);
            pos = end + 1;
        }
        if (!d.empty() && rank < bestRank) {
            bestRank = rank;
            bestDisp = d;
            if (!x.empty()) bestXauth = x;
        }
    }
    closedir(proc);
    if (dispOut.empty()) dispOut = bestDisp;
    if (xauthOut.empty()) xauthOut = bestXauth;
}

// ---------------------------------------------------------------------------
// H.264 Encoder (h264_nvenc primary -> libx264 fallback) via libavcodec.so.58
// ---------------------------------------------------------------------------
class LinuxH264Encoder {
    AvApi &av_;
    int width_ = 0;
    int height_ = 0;
    int bitrateKbps_ = 12000;
    bool hardware_ = false;
    int pixFmt_ = 23; // 23 = AV_PIX_FMT_NV12, 0 = AV_PIX_FMT_YUV420P
    void *ctx_ = nullptr;
    void *frame_ = nullptr;
    void *pkt_ = nullptr;
    void *sws_ = nullptr;
    int64_t pts_ = 0;

    // FFmpeg 4.4 AVFrame offsets (verified on Ubuntu 22.04 x86_64 libavutil.so.56)
    static constexpr size_t kFrameDataOffset = 0;
    static constexpr size_t kFrameLinesizeOffset = 64;
    static constexpr size_t kFrameWidthOffset = 104;
    static constexpr size_t kFrameHeightOffset = 108;
    static constexpr size_t kFrameFormatOffset = 116;
    static constexpr size_t kFramePictTypeOffset = 124;
    static constexpr size_t kFramePtsOffset = 136;

    // FFmpeg 4.4 AVPacket offsets (verified on Ubuntu 22.04 x86_64 libavcodec.so.58)
    static constexpr size_t kPacketDataOffset = 24;
    static constexpr size_t kPacketSizeOffset = 32;

    template <typename T>
    static T &fieldAt(void *base, size_t off) {
        return *reinterpret_cast<T *>(static_cast<uint8_t *>(base) + off);
    }

    bool openEncoder(const char *name, int pixFmt, bool isHw) {
        void *codec = av_.avcodec_find_encoder_by_name(name);
        if (!codec) return false;
        void *ctx = av_.avcodec_alloc_context3(codec);
        if (!ctx) return false;

        int64_t bps = int64_t(std::clamp(bitrateKbps_, 1000, 40000)) * 1000;
        av_.av_opt_set_image_size(ctx, "video_size", width_, height_, 0);
        av_.av_opt_set_int(ctx, "pixel_format", pixFmt, 0);
        av_.av_opt_set_int(ctx, "b", bps, 0);
        av_.av_opt_set_int(ctx, "maxrate", bps, 0);
        av_.av_opt_set_int(ctx, "bufsize", std::max<int64_t>(bps / 3, 500000), 0);
        av_.av_opt_set_int(ctx, "g", 120, 0);
        av_.av_opt_set_int(ctx, "bf", 0, 0);
        av_.av_opt_set(ctx, "time_base", "1/60", 0);

        if (isHw) {
            av_.av_opt_set(ctx, "preset", "p1", 1);
            av_.av_opt_set(ctx, "tune", "ull", 1);
            av_.av_opt_set(ctx, "rc", "cbr", 1);
            av_.av_opt_set(ctx, "zerolatency", "1", 1);
            av_.av_opt_set(ctx, "delay", "0", 1);
            av_.av_opt_set(ctx, "forced-idr", "1", 1);
        } else {
            av_.av_opt_set(ctx, "preset", "ultrafast", 1);
            av_.av_opt_set(ctx, "tune", "zerolatency", 1);
            av_.av_opt_set(ctx, "x264-params", "repeat-headers=1:annexb=1", 1);
        }

        if (av_.avcodec_open2(ctx, codec, nullptr) < 0) {
            av_.avcodec_free_context(&ctx);
            return false;
        }
        ctx_ = ctx;
        pixFmt_ = pixFmt;
        hardware_ = isHw;
        return true;
    }

public:
    explicit LinuxH264Encoder(AvApi &av) : av_(av) {}
    ~LinuxH264Encoder() { close(); }

    bool isHardware() const { return hardware_; }

    bool init(int w, int h, int bitrateKbps) {
        close();
        width_ = w & ~1;
        height_ = h & ~1;
        bitrateKbps_ = std::clamp(bitrateKbps, 1000, 40000);
        pts_ = 0;

        if (!openEncoder("h264_nvenc", 23 /*NV12*/, true)) {
            if (!openEncoder("libx264", 0 /*YUV420P*/, false)) {
                fprintf(stderr, "QuickViewLinuxHost: neither h264_nvenc nor libx264 available\n");
                return false;
            }
        }

        frame_ = av_.av_frame_alloc();
        pkt_ = av_.av_packet_alloc();
        if (!frame_ || !pkt_) {
            close();
            return false;
        }
        fieldAt<int32_t>(frame_, kFrameWidthOffset) = width_;
        fieldAt<int32_t>(frame_, kFrameHeightOffset) = height_;
        fieldAt<int32_t>(frame_, kFrameFormatOffset) = pixFmt_;
        if (av_.av_frame_get_buffer(frame_, 32) < 0) {
            close();
            return false;
        }
        // AV_PIX_FMT_BGRA = 28, SWS_FAST_BILINEAR = 1
        sws_ = av_.sws_getContext(width_, height_, 28, width_, height_, pixFmt_, 1, nullptr, nullptr, nullptr);
        if (!sws_) {
            close();
            return false;
        }
        return true;
    }

    void close() {
        if (sws_) {
            av_.sws_freeContext(sws_);
            sws_ = nullptr;
        }
        if (pkt_) {
            av_.av_packet_free(&pkt_);
            pkt_ = nullptr;
        }
        if (frame_) {
            av_.av_frame_free(&frame_);
            frame_ = nullptr;
        }
        if (ctx_) {
            av_.avcodec_free_context(&ctx_);
            ctx_ = nullptr;
        }
    }

    bool encodeBgra(const uint8_t *bgra, int stride, bool forceIdr, std::vector<uint8_t> &outAnnexB) {
        outAnnexB.clear();
        if (!ctx_ || !frame_ || !sws_) return false;
        if (av_.av_frame_make_writable(frame_) < 0) return false;

        const uint8_t *srcSlice[4] = {bgra, nullptr, nullptr, nullptr};
        int srcStride[4] = {stride, 0, 0, 0};
        uint8_t *const *dstData = &fieldAt<uint8_t *>(frame_, kFrameDataOffset);
        const int *dstLinesize = &fieldAt<int32_t>(frame_, kFrameLinesizeOffset);
        av_.sws_scale(sws_, srcSlice, srcStride, 0, height_, const_cast<uint8_t *const *>(dstData), dstLinesize);

        fieldAt<int32_t>(frame_, kFramePictTypeOffset) = forceIdr ? 1 /*AV_PICTURE_TYPE_I*/ : 0;
        fieldAt<int64_t>(frame_, kFramePtsOffset) = pts_++;

        if (av_.avcodec_send_frame(ctx_, frame_) < 0) return false;
        while (true) {
            int rc = av_.avcodec_receive_packet(ctx_, pkt_);
            if (rc == -EAGAIN || rc < 0) break;
            uint8_t *pdata = fieldAt<uint8_t *>(pkt_, kPacketDataOffset);
            int32_t psize = fieldAt<int32_t>(pkt_, kPacketSizeOffset);
            if (pdata && psize > 0) {
                outAnnexB.insert(outAnnexB.end(), pdata, pdata + psize);
            }
            av_.av_packet_unref(pkt_);
            break;
        }
        return !outAnnexB.empty();
    }
};

// ---------------------------------------------------------------------------
// XShm / XImage Screen Capture + XDamage
// ---------------------------------------------------------------------------
class X11Capturer {
    X11Api &x_;
    Display *dpy_ = nullptr;
    Window root_ = 0;
    int screen_ = 0;
    int width_ = 0;
    int height_ = 0;

    bool shmOk_ = false;
    XImage *shmImg_ = nullptr;
    XShmSegmentInfo shmInfo_{};

    Damage damage_ = 0;
    int damageEventBase_ = 0;

public:
    explicit X11Capturer(X11Api &x) : x_(x) {}
    ~X11Capturer() { close(); }

    int width() const { return width_; }
    int height() const { return height_; }
    Display *display() const { return dpy_; }

    bool init(const char *dispName) {
        dpy_ = x_.XOpenDisplay(dispName && *dispName ? dispName : nullptr);
        if (!dpy_) return false;
        screen_ = x_.XDefaultScreen(dpy_);
        root_ = x_.XRootWindow(dpy_, screen_);
        width_ = x_.XDisplayWidth(dpy_, screen_) & ~1;
        height_ = x_.XDisplayHeight(dpy_, screen_) & ~1;
        if (width_ < 16 || height_ < 16) return false;

        if (x_.XShmQueryExtension && x_.XShmQueryExtension(dpy_) &&
            x_.XShmCreateImage && x_.XShmAttach && x_.XShmGetImage) {
            Visual *vis = x_.XDefaultVisual(dpy_, screen_);
            int depth = x_.XDefaultDepth(dpy_, screen_);
            shmImg_ = x_.XShmCreateImage(dpy_, vis, unsigned(depth), ZPixmap, nullptr, &shmInfo_,
                                         unsigned(width_), unsigned(height_));
            if (shmImg_) {
                size_t bytes = size_t(shmImg_->bytes_per_line) * size_t(shmImg_->height);
                shmInfo_.shmid = shmget(IPC_PRIVATE, bytes, IPC_CREAT | 0600);
                if (shmInfo_.shmid >= 0) {
                    shmInfo_.shmaddr = static_cast<char *>(shmat(shmInfo_.shmid, nullptr, 0));
                    if (shmInfo_.shmaddr != reinterpret_cast<char *>(-1)) {
                        shmImg_->data = shmInfo_.shmaddr;
                        shmInfo_.readOnly = 0;
                        if (x_.XShmAttach(dpy_, &shmInfo_)) {
                            x_.XSync(dpy_, 0);
                            shmctl(shmInfo_.shmid, IPC_RMID, nullptr);
                            shmOk_ = true;
                        } else {
                            shmdt(shmInfo_.shmaddr);
                            shmctl(shmInfo_.shmid, IPC_RMID, nullptr);
                            x_.XDestroyImage(shmImg_);
                            shmImg_ = nullptr;
                        }
                    } else {
                        shmctl(shmInfo_.shmid, IPC_RMID, nullptr);
                        x_.XDestroyImage(shmImg_);
                        shmImg_ = nullptr;
                    }
                } else {
                    x_.XDestroyImage(shmImg_);
                    shmImg_ = nullptr;
                }
            }
        }

        int errBase = 0;
        if (x_.XDamageQueryExtension && x_.XDamageCreate && x_.XDamageSubtract &&
            x_.XDamageQueryExtension(dpy_, &damageEventBase_, &errBase)) {
            damage_ = x_.XDamageCreate(dpy_, root_, XDamageReportNonEmpty);
            if (damage_) {
                x_.XDamageSubtract(dpy_, damage_, 0, 0);
            }
        }
        x_.XSync(dpy_, 0);
        return true;
    }

    bool pollDirty() {
        if (!damage_) return true;
        bool dirty = false;
        while (x_.XPending(dpy_) > 0) {
            XEvent ev{};
            x_.XNextEvent(dpy_, &ev);
            if (ev.type == damageEventBase_) {
                dirty = true;
            }
        }
        if (dirty) {
            x_.XDamageSubtract(dpy_, damage_, 0, 0);
        }
        return dirty;
    }

    bool grab(std::vector<uint8_t> &fallbackBuf, const uint8_t *&outPtr, int &outStride) {
        if (shmOk_ && shmImg_) {
            if (x_.XShmGetImage(dpy_, root_, shmImg_, 0, 0, AllPlanes)) {
                outPtr = reinterpret_cast<const uint8_t *>(shmImg_->data);
                outStride = shmImg_->bytes_per_line;
                return true;
            }
        }
        XImage *img = x_.XGetImage(dpy_, root_, 0, 0, unsigned(width_), unsigned(height_), AllPlanes, ZPixmap);
        if (!img || !img->data) {
            if (img) x_.XDestroyImage(img);
            return false;
        }
        size_t sz = size_t(img->bytes_per_line) * size_t(height_);
        fallbackBuf.resize(sz);
        std::memcpy(fallbackBuf.data(), img->data, sz);
        outPtr = fallbackBuf.data();
        outStride = img->bytes_per_line;
        x_.XDestroyImage(img);
        return true;
    }

    bool captureCursorQvc1(unsigned long &lastSerial, std::vector<uint8_t> &out) {
        out.clear();
        if (!x_.XFixesGetCursorImage) return false;
        XFixesCursorImage *ci = x_.XFixesGetCursorImage(dpy_);
        if (!ci) return false;
        if (ci->cursor_serial == lastSerial || ci->width == 0 || ci->height == 0 || !ci->pixels) {
            x_.XFree(ci);
            return false;
        }
        lastSerial = ci->cursor_serial;
        int cw = ci->width;
        int ch = ci->height;
        int lw = std::clamp(cw, 1, 96);
        int lh = std::clamp(ch, 1, 96);
        int hx = std::min(lw - 1, int(ci->xhot) * lw / std::max(1, cw));
        int hy = std::min(lh - 1, int(ci->yhot) * lh / std::max(1, ch));
        int sw = 2 * lw;
        int sh = 2 * lh;
        out.resize(8 + size_t(sw) * size_t(sh) * 4);
        out[0] = 'Q';
        out[1] = 'V';
        out[2] = 'C';
        out[3] = '1';
        out[4] = uint8_t(lw);
        out[5] = uint8_t(lh);
        out[6] = uint8_t(std::max(0, hx));
        out[7] = uint8_t(std::max(0, hy));
        uint8_t *dst = out.data() + 8;
        for (int y = 0; y < sh; ++y) {
            int sy = std::min(ch - 1, y * ch / sh);
            for (int x = 0; x < sw; ++x) {
                int sx = std::min(cw - 1, x * cw / sw);
                uint32_t px = uint32_t(ci->pixels[sy * cw + sx]);
                uint8_t *p = dst + 4 * (y * sw + x);
                p[0] = uint8_t(px & 0xFF);         // B
                p[1] = uint8_t((px >> 8) & 0xFF);  // G
                p[2] = uint8_t((px >> 16) & 0xFF); // R
                p[3] = uint8_t((px >> 24) & 0xFF); // A
            }
        }
        x_.XFree(ci);
        return true;
    }

    void close() {
        if (dpy_) {
            if (damage_ && x_.XDamageDestroy) {
                x_.XDamageDestroy(dpy_, damage_);
                damage_ = 0;
            }
            if (shmOk_ && shmImg_) {
                x_.XShmDetach(dpy_, &shmInfo_);
                shmdt(shmInfo_.shmaddr);
                x_.XDestroyImage(shmImg_);
                shmImg_ = nullptr;
                shmOk_ = false;
            }
            x_.XCloseDisplay(dpy_);
            dpy_ = nullptr;
        }
    }
};

// ---------------------------------------------------------------------------
// Base64 & Clipboard Helpers (xclip)
// ---------------------------------------------------------------------------
static std::vector<uint8_t> decodeBase64(const char *b64) {
    static const int kDec[256] = {
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,62,-1,-1,-1,63,52,53,54,55,56,57,58,59,60,61,-1,-1,-1,-1,-1,-1,
        -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,-1,-1,-1,-1,-1,
        -1,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
    };
    std::vector<uint8_t> out;
    if (!b64) return out;
    uint32_t val = 0;
    int valb = -8;
    for (const unsigned char *p = reinterpret_cast<const unsigned char *>(b64); *p; ++p) {
        if (*p == '=') break;
        int d = kDec[*p];
        if (d == -1) continue;
        val = (val << 6) + uint32_t(d);
        valb += 6;
        if (valb >= 0) {
            out.push_back(uint8_t((val >> valb) & 0xFF));
            valb -= 8;
        }
    }
    return out;
}

static std::mutex g_clipLock;
static std::string g_lastClipText;

static void writeLinuxClipboard(const std::string &utf8) {
    {
        std::lock_guard<std::mutex> guard(g_clipLock);
        g_lastClipText = utf8;
    }
    std::thread([utf8]() {
        int pipefd[2];
        if (pipe(pipefd) != 0) return;
        pid_t pid = fork();
        if (pid == 0) {
            dup2(pipefd[0], STDIN_FILENO);
            close(pipefd[0]);
            close(pipefd[1]);
            int devnull = open("/dev/null", O_WRONLY);
            if (devnull >= 0) {
                dup2(devnull, STDOUT_FILENO);
                dup2(devnull, STDERR_FILENO);
                close(devnull);
            }
            execlp("xclip", "xclip", "-selection", "clipboard", "-in", nullptr);
            _exit(127);
        }
        close(pipefd[0]);
        if (pid > 0) {
            size_t off = 0;
            while (off < utf8.size()) {
                ssize_t w = write(pipefd[1], utf8.data() + off, utf8.size() - off);
                if (w <= 0) break;
                off += size_t(w);
            }
            close(pipefd[1]);
            // Note: xclip forks a background owner process and exits quickly.
            int st = 0;
            waitpid(pid, &st, 0);
        } else {
            close(pipefd[1]);
        }
    }).detach();
}

static bool readLinuxClipboard(std::string &out) {
    out.clear();
    int pipefd[2];
    if (pipe(pipefd) != 0) return false;
    pid_t pid = fork();
    if (pid == 0) {
        dup2(pipefd[1], STDOUT_FILENO);
        close(pipefd[0]);
        close(pipefd[1]);
        int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0) {
            dup2(devnull, STDERR_FILENO);
            close(devnull);
        }
        execlp("xclip", "xclip", "-selection", "clipboard", "-out", nullptr);
        _exit(127);
    }
    close(pipefd[1]);
    if (pid < 0) {
        close(pipefd[0]);
        return false;
    }
    char buf[4096];
    while (out.size() < 256 * 1024) {
        ssize_t n = read(pipefd[0], buf, sizeof(buf));
        if (n <= 0) break;
        out.append(buf, size_t(n));
    }
    close(pipefd[0]);
    int st = 0;
    waitpid(pid, &st, 0);
    return WIFEXITED(st) && WEXITSTATUS(st) == 0 && !out.empty();
}

// ---------------------------------------------------------------------------
// XTest Input Injection (Windows VK -> X11 KeySym)
// ---------------------------------------------------------------------------
static KeySym vkToKeySym(int vk) {
    if (vk >= '0' && vk <= '9') return KeySym(vk);
    if (vk >= 'A' && vk <= 'Z') return KeySym(vk + 32); // lowercase keysym
    if (vk >= 0x70 && vk <= 0x7B) return KeySym(0xFFBE + (vk - 0x70)); // F1..F12
    if (vk >= 0x60 && vk <= 0x69) return KeySym(0xFFB0 + (vk - 0x60)); // KP_0..KP_9
    switch (vk) {
    case 0x08: return 0xFF08; // BackSpace
    case 0x09: return 0xFF09; // Tab
    case 0x0D: return 0xFF0D; // Return
    case 0x10:
    case 0xA0: return 0xFFE1; // Shift_L
    case 0xA1: return 0xFFE2; // Shift_R
    case 0x11:
    case 0xA2: return 0xFFE3; // Control_L
    case 0xA3: return 0xFFE4; // Control_R
    case 0x12:
    case 0xA4: return 0xFFE9; // Alt_L
    case 0xA5: return 0xFFEA; // Alt_R
    case 0x13: return 0xFF13; // Pause
    case 0x14: return 0xFFE5; // Caps_Lock
    case 0x1B: return 0xFF1B; // Escape
    case 0x20: return 0x0020; // space
    case 0x21: return 0xFF55; // Prior (PageUp)
    case 0x22: return 0xFF56; // Next (PageDown)
    case 0x23: return 0xFF57; // End
    case 0x24: return 0xFF50; // Home
    case 0x25: return 0xFF51; // Left
    case 0x26: return 0xFF52; // Up
    case 0x27: return 0xFF53; // Right
    case 0x28: return 0xFF54; // Down
    case 0x2C: return 0xFF61; // Print
    case 0x2D: return 0xFF63; // Insert
    case 0x2E: return 0xFFFF; // Delete
    case 0x5B: return 0xFFEB; // Super_L
    case 0x5C: return 0xFFEC; // Super_R
    case 0x5D: return 0xFF67; // Menu
    case 0x6A: return 0xFFAA; // KP_Multiply
    case 0x6B: return 0xFFAB; // KP_Add
    case 0x6D: return 0xFFAD; // KP_Subtract
    case 0x6E: return 0xFFAE; // KP_Decimal
    case 0x6F: return 0xFFAF; // KP_Divide
    case 0x90: return 0xFF7F; // Num_Lock
    case 0xBA: return 0x003B; // semicolon
    case 0xBB: return 0x003D; // equal
    case 0xBC: return 0x002C; // comma
    case 0xBD: return 0x002D; // minus
    case 0xBE: return 0x002E; // period
    case 0xBF: return 0x002F; // slash
    case 0xC0: return 0x0060; // grave
    case 0xDB: return 0x005B; // bracketleft
    case 0xDC: return 0x005C; // backslash
    case 0xDD: return 0x005D; // bracketright
    case 0xDE: return 0x0027; // apostrophe
    default: return 0;
    }
}

class LinuxInput {
    X11Api &x_;
    Display *dpy_ = nullptr;
    int width_ = 1920;
    int height_ = 1080;
    std::unordered_set<unsigned int> heldKeys_;
    bool buttons_[5]{};

public:
    std::atomic<bool> capturePaused{false};
    std::atomic<bool> forceKeyframe{false};
    std::atomic<int> requestedBitrateKbps{-1};
    std::atomic<uint64_t> lastInputUs{0};

    LinuxInput(X11Api &x, int w, int h) : x_(x), width_(w), height_(h) {}
    ~LinuxInput() { close(); }

    bool init(const char *dispName) {
        dpy_ = x_.XOpenDisplay(dispName && *dispName ? dispName : nullptr);
        return dpy_ != nullptr;
    }

    void close() {
        if (dpy_) {
            releaseAll();
            x_.XCloseDisplay(dpy_);
            dpy_ = nullptr;
        }
    }

    void releaseAll() {
        if (!dpy_) return;
        for (unsigned int kc : heldKeys_) {
            x_.XTestFakeKeyEvent(dpy_, kc, 0, 0);
        }
        heldKeys_.clear();
        static const unsigned int kBtnMap[5] = {1, 3, 2, 8, 9};
        for (int i = 0; i < 5; ++i) {
            if (buttons_[i]) {
                x_.XTestFakeButtonEvent(dpy_, kBtnMap[i], 0, 0);
                buttons_[i] = false;
            }
        }
        x_.XFlush(dpy_);
    }

    void sendButton(int b, bool down) {
        if (!dpy_ || b < 0 || b > 4 || buttons_[b] == down) return;
        static const unsigned int kBtnMap[5] = {1, 3, 2, 8, 9};
        buttons_[b] = down;
        x_.XTestFakeButtonEvent(dpy_, kBtnMap[b], down ? 1 : 0, 0);
        x_.XFlush(dpy_);
    }

    void sendKeyVk(int vk, bool down) {
        if (!dpy_) return;
        KeySym ks = vkToKeySym(vk);
        if (!ks) return;
        KeyCode kc = x_.XKeysymToKeycode(dpy_, ks);
        if (!kc) return;
        if (down) heldKeys_.insert(kc);
        else heldKeys_.erase(kc);
        x_.XTestFakeKeyEvent(dpy_, kc, down ? 1 : 0, 0);
        x_.XFlush(dpy_);
    }

    void injectAsciiOrText(const char *b64) {
        if (!dpy_) return;
        auto utf8 = decodeBase64(b64);
        if (utf8.empty()) return;
        bool allAscii = std::all_of(utf8.begin(), utf8.end(), [](uint8_t c) { return c >= 0x20 && c < 0x7F; });
        if (allAscii) {
            KeyCode shiftKc = x_.XKeysymToKeycode(dpy_, 0xFFE1);
            for (uint8_t ch : utf8) {
                bool needShift = (ch >= 'A' && ch <= 'Z') ||
                                 std::strchr("~!@#$%^&*()_+{}|:\"<>?", char(ch)) != nullptr;
                KeySym ks = KeySym(ch);
                KeyCode kc = x_.XKeysymToKeycode(dpy_, ks);
                if (!kc) continue;
                if (needShift && shiftKc) x_.XTestFakeKeyEvent(dpy_, shiftKc, 1, 0);
                x_.XTestFakeKeyEvent(dpy_, kc, 1, 0);
                x_.XTestFakeKeyEvent(dpy_, kc, 0, 0);
                if (needShift && shiftKc) x_.XTestFakeKeyEvent(dpy_, shiftKc, 0, 0);
            }
            x_.XFlush(dpy_);
        } else {
            writeLinuxClipboard(std::string(utf8.begin(), utf8.end()));
        }
    }

    void handleLine(const char *line) {
        if (!dpy_ || !line) return;
        int a = 0, b = 0;
        if (sscanf(line, "m %d %d", &a, &b) == 2 && a >= 0 && b >= 0 && a < width_ && b < height_) {
            lastInputUs.store(nowUs(), std::memory_order_relaxed);
            x_.XTestFakeMotionEvent(dpy_, -1, a, b, 0);
            x_.XFlush(dpy_);
        } else if (sscanf(line, "b %d %d", &a, &b) == 2) {
            lastInputUs.store(nowUs(), std::memory_order_relaxed);
            sendButton(a, b != 0);
        } else if (sscanf(line, "k %d %d", &a, &b) == 2 || sscanf(line, "K %d %d", &a, &b) == 2) {
            lastInputUs.store(nowUs(), std::memory_order_relaxed);
            sendKeyVk(a, b != 0);
        } else if (sscanf(line, "w %d", &a) == 1) {
            if (a == 0) return;
            lastInputUs.store(nowUs(), std::memory_order_relaxed);
            unsigned int btn = (a > 0) ? 4 : 5;
            int ticks = std::clamp(std::abs(a), 1, 8);
            for (int i = 0; i < ticks; ++i) {
                x_.XTestFakeButtonEvent(dpy_, btn, 1, 0);
                x_.XTestFakeButtonEvent(dpy_, btn, 0, 0);
            }
            x_.XFlush(dpy_);
        } else if (sscanf(line, "h %d", &a) == 1) {
            if (a == 0) return;
            lastInputUs.store(nowUs(), std::memory_order_relaxed);
            unsigned int btn = (a > 0) ? 7 : 6;
            int ticks = std::clamp(std::abs(a), 1, 8);
            for (int i = 0; i < ticks; ++i) {
                x_.XTestFakeButtonEvent(dpy_, btn, 1, 0);
                x_.XTestFakeButtonEvent(dpy_, btn, 0, 0);
            }
            x_.XFlush(dpy_);
        } else if (line[0] == 't' && line[1] == ' ') {
            lastInputUs.store(nowUs(), std::memory_order_relaxed);
            injectAsciiOrText(line + 2);
        } else if (line[0] == 'C' && line[1] == ' ') {
            auto utf8 = decodeBase64(line + 2);
            if (!utf8.empty()) {
                writeLinuxClipboard(std::string(utf8.begin(), utf8.end()));
            }
        } else if (sscanf(line, "P %d", &a) == 1) {
            bool paused = a != 0;
            capturePaused.store(paused, std::memory_order_relaxed);
            if (!paused) forceKeyframe.store(true, std::memory_order_relaxed);
        } else if (sscanf(line, "B %d", &a) == 1) {
            requestedBitrateKbps.store(a, std::memory_order_relaxed);
        } else if (line[0] == 'r') {
            releaseAll();
        }
    }
};

static void onSignal(int) {
    g_stopping.store(true, std::memory_order_relaxed);
}

} // namespace

int main(int argc, char **argv) {
    signal(SIGPIPE, SIG_IGN);
    signal(SIGTERM, onSignal);
    signal(SIGINT, onSignal);

    int bitrateKbps = 12000;
    pid_t parentPid = 0;
    std::string dispArg;
    std::string xauthArg;
    std::string logFile;

    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        if (a == "--bitrate" && i + 1 < argc) bitrateKbps = atoi(argv[++i]);
        else if (a == "--parent-pid" && i + 1 < argc) parentPid = pid_t(atol(argv[++i]));
        else if (a == "--display" && i + 1 < argc) dispArg = argv[++i];
        else if (a == "--xauthority" && i + 1 < argc) xauthArg = argv[++i];
        else if (a == "--log-file" && i + 1 < argc) logFile = argv[++i];
    }

    if (!logFile.empty()) {
        std::string prev = logFile + ".prev";
        rename(logFile.c_str(), prev.c_str());
        int fd = open(logFile.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0644);
        if (fd >= 0) {
            dup2(fd, STDERR_FILENO);
            close(fd);
            setvbuf(stderr, nullptr, _IONBF, 0);
        }
    }

    detectX11Env(dispArg, xauthArg);
    if (!dispArg.empty()) setenv("DISPLAY", dispArg.c_str(), 1);
    if (!xauthArg.empty()) setenv("XAUTHORITY", xauthArg.c_str(), 1);

    X11Api x11;
    AvApi av;
    if (!x11.load() || !av.load()) {
        return 1;
    }
    x11.XInitThreads();
    if (x11.XSetErrorHandler) x11.XSetErrorHandler(x11ErrorHandler);

    X11Capturer capturer(x11);
    if (!capturer.init(dispArg.c_str())) {
        fprintf(stderr, "QuickViewLinuxHost: XOpenDisplay failed (DISPLAY='%s' XAUTHORITY='%s')\n",
                dispArg.c_str(), xauthArg.c_str());
        return 1;
    }

    LinuxH264Encoder encoder(av);
    if (!encoder.init(capturer.width(), capturer.height(), bitrateKbps)) {
        return 1;
    }

    LinuxInput input(x11, capturer.width(), capturer.height());
    if (!input.init(dispArg.c_str())) {
        fprintf(stderr, "QuickViewLinuxHost: input XOpenDisplay failed\n");
        return 1;
    }

    fprintf(stderr, "QuickViewLinuxHost pipeline: %dx%d hw_enc=%d display=%s\n",
            capturer.width(), capturer.height(), encoder.isHardware() ? 1 : 0, dispArg.c_str());

    int srv = socket(AF_INET, SOCK_STREAM, 0);
    if (srv < 0) return 1;
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    if (bind(srv, reinterpret_cast<sockaddr *>(&addr), sizeof(addr)) != 0 || listen(srv, 1) != 0) {
        close(srv);
        return 1;
    }
    socklen_t addrLen = sizeof(addr);
    getsockname(srv, reinterpret_cast<sockaddr *>(&addr), &addrLen);
    uint16_t port = ntohs(addr.sin_port);
    std::string token = makeToken32();

    printf("QUICKVIEW_HOST_READY %u %s\n", unsigned(port), token.c_str());
    fflush(stdout);

    fd_set rset;
    FD_ZERO(&rset);
    FD_SET(srv, &rset);
    timeval tv{10, 0};
    if (select(srv + 1, &rset, nullptr, nullptr, &tv) <= 0) {
        fprintf(stderr, "QuickViewLinuxHost: accept timeout\n");
        close(srv);
        return 1;
    }
    g_clientSock = accept(srv, nullptr, nullptr);
    close(srv);
    if (g_clientSock < 0) return 1;

    int one = 1;
    setsockopt(g_clientSock, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
    timeval rcvTv{5, 0};
    setsockopt(g_clientSock, SOL_SOCKET, SO_RCVTIMEO, &rcvTv, sizeof(rcvTv));

    char gotToken[32]{};
    size_t got = 0;
    while (got < 32) {
        ssize_t r = recv(g_clientSock, gotToken + got, 32 - got, 0);
        if (r <= 0) {
            close(g_clientSock);
            return 1;
        }
        got += size_t(r);
    }
    if (std::memcmp(gotToken, token.data(), 32) != 0) {
        close(g_clientSock);
        return 1;
    }
    rcvTv = timeval{0, 0};
    setsockopt(g_clientSock, SOL_SOCKET, SO_RCVTIMEO, &rcvTv, sizeof(rcvTv));

    uint32_t wh[2] = {htonl(uint32_t(capturer.width())), htonl(uint32_t(capturer.height()))};
    if (!sendAll(wh, 8)) {
        close(g_clientSock);
        return 1;
    }

    unsigned long lastCursorSerial = 0;
    std::vector<uint8_t> cursorQvc1;
    if (capturer.captureCursorQvc1(lastCursorSerial, cursorQvc1)) {
        sendFramed(0x40000000u, 0, 0, cursorQvc1.data(), cursorQvc1.size());
    }

    std::thread inputThread([&]() {
        std::string acc;
        char buf[8192];
        while (!g_stopping.load(std::memory_order_relaxed)) {
            ssize_t r = recv(g_clientSock, buf, sizeof(buf), 0);
            if (r <= 0) {
                if (r < 0 && errno == EINTR) continue;
                break;
            }
            acc.append(buf, size_t(r));
            size_t pos = 0;
            while (true) {
                size_t nl = acc.find('\n', pos);
                if (nl == std::string::npos) break;
                acc[nl] = '\0';
                input.handleLine(acc.data() + pos);
                pos = nl + 1;
            }
            if (pos > 0) acc.erase(0, pos);
            if (acc.size() > 1024 * 1024) break;
        }
        g_stopping.store(true, std::memory_order_relaxed);
    });

    std::thread clipThread([&]() {
        std::string initial;
        if (readLinuxClipboard(initial)) {
            std::lock_guard<std::mutex> guard(g_clipLock);
            g_lastClipText = initial;
        }
        while (!g_stopping.load(std::memory_order_relaxed)) {
            usleep(400000);
            if (g_stopping.load(std::memory_order_relaxed)) break;
            std::string cur;
            if (readLinuxClipboard(cur)) {
                bool changed = false;
                {
                    std::lock_guard<std::mutex> guard(g_clipLock);
                    if (cur != g_lastClipText) {
                        g_lastClipText = cur;
                        changed = true;
                    }
                }
                if (changed && !sendFramed(0x20000000u, 0, 0, cur.data(), cur.size())) {
                    break;
                }
            }
        }
    });

    uint32_t seq = 0;
    uint64_t lastTickUs = 0;
    uint64_t lastChangeUs = 0;
    uint64_t lastCursorUs = 0;
    int lastBitrate = bitrateKbps;
    static constexpr uint64_t kActiveIntervalUs = 16667;
    static constexpr uint64_t kIdleIntervalUs = 50000;
    static constexpr uint64_t kActiveWindowUs = 1500000;
    const size_t rowBytes = size_t(capturer.width()) * 4;
    std::vector<uint8_t> prevFrame(rowBytes * size_t(capturer.height()));
    bool hasPrevFrame = false;
    std::vector<uint8_t> fallbackBuf;
    std::vector<uint8_t> annexB;

    while (!g_stopping.load(std::memory_order_relaxed)) {
        if (parentPid > 0 && kill(parentPid, 0) != 0 && errno == ESRCH) {
            break;
        }
        int reqBr = input.requestedBitrateKbps.exchange(-1, std::memory_order_relaxed);
        if (reqBr >= 0) {
            int targetBr = (reqBr == 0) ? bitrateKbps : std::clamp(reqBr, 1000, 40000);
            if (targetBr != lastBitrate) {
                lastBitrate = targetBr;
                if (encoder.init(capturer.width(), capturer.height(), targetBr)) {
                    input.forceKeyframe.store(true, std::memory_order_relaxed);
                    fprintf(stderr, "QuickViewLinuxHost bitrate switched to %d kbps\n", targetBr);
                }
            }
        }
        if (input.capturePaused.load(std::memory_order_relaxed)) {
            usleep(50000);
            continue;
        }

        if (lastTickUs > 0) {
            uint64_t now = nowUs();
            bool isActive = (now - lastChangeUs < kActiveWindowUs) ||
                            (now - input.lastInputUs.load(std::memory_order_relaxed) < kActiveWindowUs);
            uint64_t intervalUs = isActive ? kActiveIntervalUs : kIdleIntervalUs;
            uint64_t nextTickUs = lastTickUs + intervalUs;
            while (!g_stopping.load(std::memory_order_relaxed)) {
                now = nowUs();
                if (now >= nextTickUs) break;
                if (input.forceKeyframe.load(std::memory_order_relaxed) || capturer.pollDirty()) break;
                uint64_t rem = nextTickUs - now;
                usleep(useconds_t(std::min<uint64_t>(rem, 4000)));
            }
            if (g_stopping.load(std::memory_order_relaxed)) break;
        }

        uint64_t now = nowUs();
        if (now - lastCursorUs >= 50000) {
            lastCursorUs = now;
            if (capturer.captureCursorQvc1(lastCursorSerial, cursorQvc1)) {
                if (!sendFramed(0x40000000u, 0, 0, cursorQvc1.data(), cursorQvc1.size())) break;
            }
        }

        capturer.pollDirty();
        const uint8_t *bgra = nullptr;
        int stride = 0;
        if (!capturer.grab(fallbackBuf, bgra, stride)) {
            lastTickUs = nowUs();
            usleep(16000);
            continue;
        }

        bool changed = !hasPrevFrame;
        if (!changed) {
            for (int y = 0; y < capturer.height(); ++y) {
                if (std::memcmp(bgra + size_t(y) * size_t(stride),
                                prevFrame.data() + size_t(y) * rowBytes,
                                rowBytes) != 0) {
                    changed = true;
                    break;
                }
            }
        }

        bool forceIdr = (seq == 0) || input.forceKeyframe.exchange(false, std::memory_order_relaxed);
        if (changed || forceIdr) {
            for (int y = 0; y < capturer.height(); ++y) {
                std::memcpy(prevFrame.data() + size_t(y) * rowBytes,
                            bgra + size_t(y) * size_t(stride),
                            rowBytes);
            }
            hasPrevFrame = true;
            uint64_t ts = nowUs();
            if (encoder.encodeBgra(bgra, stride, forceIdr, annexB)) {
                lastChangeUs = ts;
                ++seq;
                if (!sendFramed(0, seq, ts, annexB.data(), annexB.size())) break;
            }
        }
        lastTickUs = nowUs();
    }

    g_stopping.store(true, std::memory_order_relaxed);
    if (g_clientSock >= 0) {
        shutdown(g_clientSock, SHUT_RDWR);
        close(g_clientSock);
        g_clientSock = -1;
    }
    if (inputThread.joinable()) inputThread.join();
    if (clipThread.joinable()) clipThread.join();
    input.close();
    capturer.close();
    encoder.close();
    return 0;
}
