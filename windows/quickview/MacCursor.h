#pragma once
#include <windows.h>
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <mutex>
#include <vector>

// Local hardware pointer; the SSH side channel only updates its shape.
// All handles and menu mutations belong to the UI thread.
class MacCursor {
    static constexpr UINT normal = 0x7010, large = 0x7020, system = 0x7030;
    HANDLE pipe = nullptr;
    HMENU menu = nullptr;
    UINT choice = normal;
    HCURSOR custom = nullptr;
    std::vector<BYTE> pending, shape, inlinePending;
    std::mutex inlineLock;
    unsigned changes = 0;
    FILE *log = nullptr;

    static HCURSOR make(const BYTE *data, UINT dpi, bool big) {
        const int sw = 2*data[4], sh = 2*data[5];
        double scale = std::clamp(double(dpi)/96.0*(big ? 1.5 : 1.),1., 3.);
        int w = std::clamp(int(std::lround(data[4]*scale)),1,192);
        int h = std::clamp(int(std::lround(data[5]*scale)),1,192);
        BITMAPINFO bi{};
        auto &head = bi.bmiHeader;
        head.biSize = sizeof(head);
        head.biWidth = w;
        head.biHeight = -h;
        head.biPlanes = 1;
        head.biBitCount = 32;
        void *dst = nullptr;
        HBITMAP color = CreateDIBSection(nullptr,&bi,DIB_RGB_COLORS,&dst,nullptr,0);
        if (!color) return nullptr;
        size_t pitch = ((w+15)/16)*2;
        std::vector<BYTE> mask(pitch*h);
        const BYTE *src = data+8;
        auto point = [&](int x,int y) {
            return src+4*(std::clamp(y,0,sh-1)*sw+std::clamp(x,0,sw-1));
        };
        // Resample premultiplied color and alpha together. At 100% the four
        // taps cover exactly one 2x2 source block.
        for (int y=0;y<h;++y) for (int x=0;x<w;++x) {
            double fx=(x+.5)*sw/w-.5, fy=(y+.5)*sh/h-.5;
            int ix=int(std::floor(fx)), iy=int(std::floor(fy));
            double a=fx-ix,b=fy-iy;
            BYTE *p=static_cast<BYTE*>(dst)+4*(y*w+x);
            for (int k=0;k<4;++k) {
                double upper=(1-a)*point(ix,iy)[k]+a*point(ix+1,iy)[k];
                double lower=(1-a)*point(ix,iy+1)[k]+a*point(ix+1,iy+1)[k];
                p[k]=BYTE(std::lround((1-b)*upper+b*lower));
            }
            if (!p[3]) mask[y*pitch+x/8]|=BYTE(128u>>(x%8));
        }
        ICONINFO icon{};
        icon.xHotspot=std::min(w-1,MulDiv(data[6],w,data[4]));
        icon.yHotspot=std::min(h-1,MulDiv(data[7],h,data[5]));
        icon.hbmColor=color;
        icon.hbmMask=CreateBitmap(w,h,1,1,mask.data());
        HCURSOR result=icon.hbmMask ? CreateIconIndirect(&icon) : nullptr;
        if (icon.hbmMask) DeleteObject(icon.hbmMask);
        DeleteObject(color);
        return result;
    }

    void replace(HCURSOR next) {
        HCURSOR old = custom;
        custom=next;
        if (old) {
            if (GetCursor()==old) SetCursor(current());
            DestroyCursor(old);
        }
    }

    bool parse() {
        size_t pos=0;
        while (pending.size()-pos>=8) {
            const BYTE *p=pending.data()+pos;
            if (memcmp(p,"QVC1",4) || !p[4] || p[4]>96 || !p[5] || p[5]>96 ||
                p[6]>=p[4] || p[7]>=p[5]) {
                disconnect();
                return true;
            }
            size_t n=8+size_t(p[4])*p[5]*16;
            if (pending.size()-pos<n) break;
            shape.assign(p,p+n);
            pos+=n;
        }
        if (pos) pending.erase(pending.begin(),pending.begin()+pos);
        return pos>0;
    }

    void disconnect() {
        pipe=nullptr;
        pending.clear();
        shape.clear();
        replace(nullptr);
        if (log) fprintf(log,"cursor feed ended; using Windows arrow\n");
    }
    void installMenu(HWND window) {
        if (GetWindowLongPtrW(window, GWL_STYLE) & WS_CHILD) return;
        HMENU main=GetSystemMenu(window,FALSE);
        if (!main) return;
        menu=CreatePopupMenu();
        if (!menu) return;
        AppendMenuW(menu,MF_STRING,normal,L"跟随 Mac");
        AppendMenuW(menu,MF_STRING,large,L"跟随 Mac（大号）");
        AppendMenuW(menu,MF_STRING,system,L"Windows 箭头");
        CheckMenuRadioItem(menu,normal,system,choice,MF_BYCOMMAND);
        if (!InsertMenuW(main,0,MF_BYPOSITION|MF_POPUP,reinterpret_cast<UINT_PTR>(menu),L"光标样式")) {
            DestroyMenu(menu);menu=nullptr;return;
        }
        InsertMenuW(main,1,MF_BYPOSITION|MF_SEPARATOR,0,nullptr);
    }
public:
    HCURSOR current() const {return custom ? custom : LoadCursor(nullptr,IDC_ARROW);}
    const wchar_t *label() const {
        return !custom ? L"Windows 箭头" : choice==large ? L"Mac 大号 · 本地" : L"Mac 样式 · 本地";
    }
    void init(HWND window, FILE *file, bool big, bool windows) {
        log=file;
        HANDLE in=GetStdHandle(STD_INPUT_HANDLE);
        if (!in || in==INVALID_HANDLE_VALUE || GetFileType(in)!=FILE_TYPE_PIPE) return;
        pipe=in;
        choice=windows ? system : big ? large : normal;
        installMenu(window);
    }
    void enableInline(HWND window, FILE *file, bool big, bool windows) {
        log = file;
        choice = windows ? system : big ? large : normal;
        installMenu(window);
    }
    void pushInline(const BYTE *data, size_t len) {
        std::lock_guard<std::mutex> guard(inlineLock);
        inlinePending.insert(inlinePending.end(), data, data + len);
    }
    void refresh(HWND window) {
        HCURSOR h=choice==system || shape.empty() ? nullptr :
                  make(shape.data(),GetDpiForWindow(window),choice==large);
        replace(h);
        if (h && ++changes<=16)
            fprintf(log,"cursor shape %ux%u hot=%u,%u dpi=%u large=%u\n",
                    unsigned(shape[4]),unsigned(shape[5]),unsigned(shape[6]),unsigned(shape[7]),
                    GetDpiForWindow(window),unsigned(choice==large));
    }
    bool select(HWND window,UINT cmd) {
        if (!log || (cmd!=normal && cmd!=large && cmd!=system)) return false;
        choice=cmd;
        if (menu) CheckMenuRadioItem(menu,normal,system,choice,MF_BYCOMMAND);
        refresh(window);
        fprintf(log,"cursor selection=%u\n",choice);
        return true;
    }
    bool selectStyle(HWND window, WPARAM style) {
        static constexpr UINT choices[] = {normal, large, system};
        return style < _countof(choices) && select(window, choices[style]);
    }
    bool poll(HWND window) {
        bool changed = false;
        {
            std::lock_guard<std::mutex> guard(inlineLock);
            if (!inlinePending.empty()) {
                pending.insert(pending.end(), inlinePending.begin(), inlinePending.end());
                inlinePending.clear();
                changed = parse() || changed;
            }
        }
        if (pipe) {
            BYTE buf[16384];
            // Never block decoding or the window while an image is in flight.
            for(int i=0;i<16 && pipe;++i) {
                DWORD avail=0,got=0;
                if (!PeekNamedPipe(pipe,nullptr,0,nullptr,&avail,nullptr)) {
                    disconnect();return true;
                }
                if (!avail) break;
                if (!ReadFile(pipe,buf,std::min<DWORD>(avail,sizeof(buf)),&got,nullptr) || !got) {
                    disconnect();return true;
                }
                pending.insert(pending.end(),buf,buf+got);
                changed=parse()||changed;
            }
        }
        if (changed) refresh(window);
        return changed;
    }
    ~MacCursor() { replace(nullptr); }
};
