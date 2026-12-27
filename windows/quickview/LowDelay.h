#pragma once
#include <cstdint>
#include <vector>

// QuickView Host specifies AllowFrameReordering=false and emits a single
// reference picture. Some VideoToolbox sessions omit the VUI entirely.
// In that case the Windows decoder can wait for a full reorder buffer on
// every IDR. Describe this specific stream to the decoder. Leave existing
// VUI data and all other profiles / parameter-set layouts untouched.
namespace quickview {
struct BitReader {
    const uint8_t *p;
    size_t size;
    size_t bit = 0;
    bool valid = true;

    unsigned get(unsigned n) {
        if (!valid || n > 31 || bit + n > size * 8) {
            valid = false;
            return 0;
        }
        unsigned result = 0;
        while (n--) {
            result = (result << 1) | ((p[bit / 8] >> (7 - bit % 8)) & 1);
            ++bit;
        }
        return result;
    }
    unsigned ue() {
        unsigned n = 0;
        while (valid && get(1) == 0 && n < 30) ++n;
        if (n == 30) valid = false;
        return ((1u << n) - 1) + get(n);
    }
};

inline bool describeLowDelay(std::vector<uint8_t>& data) {
    if (data.size() < 14 || data[0] || data[1] || data[2] || data[3] != 1 ||
        (data[4] & 31) != 7 || data[5] != 100)
        return false;
    size_t end = 5;
    for (; end < 132 && end + 4 <= data.size(); ++end) {
        if (data[end] || data[end+1]) continue;
        if (!data[end+2] && data[end+3] == 1) break;
        // No escape sequences occur in the short parameter sets we support.
        if (data[end+2] <= 3) return false;
    }
    if (end >= 132 || end + 4 > data.size() || end < 10) return false;
    BitReader r{data.data()+4,end-4};
    r.bit = 32; // NAL header, profile, constraints, level
    r.ue(); // seq_parameter_set_id
    if (r.ue()!=1 || r.ue() || r.ue() || r.get(2)) return false; // 4:2:0 8-bit, no scaling list
    r.ue(); // log2_max_frame_num_minus4
    if (r.ue()!=0) return false; // pic_order_cnt_type
    r.ue();
    if (r.ue()!=1) return false; // max_num_ref_frames
    r.get(1); r.ue(); r.ue(); // gaps, width, height
    if (!r.get(1)) return false; // progressive
    r.get(1);
    if (r.get(1)) for (int i=0;i<4;i++) r.ue(); // cropping
    size_t write = r.bit;
    if (r.get(2)!=1 || !r.valid || (r.bit+7)/8!=r.size) return false; // no VUI, rbsp_stop_one_bit
    while (r.bit<r.size*8) if(r.get(1)) return false;
    std::vector<uint8_t> sps(data.begin()+4,data.begin()+end);
    auto put = [&](unsigned value) {
        if (write/8 == sps.size()) sps.push_back(0);
        uint8_t mask=uint8_t(128u >> (write%8));
        if(value) sps[write/8] |= mask;
        else sps[write/8] &= uint8_t(~mask);
        ++write;
    };
    auto ue = [&](unsigned value) {
        unsigned code=value+1, bits=0;
        for(unsigned j=code; j>1; j>>=1) ++bits;
        for(unsigned j=0;j<bits;++j) put(0);
        for(int j=int(bits);j>=0;--j) put((code>>j)&1);
    };
    put(1); // vui_parameters_present_flag
    for(int i=0;i<8;++i)put(0); // no optional aspect, timing or HRD data
    put(1); put(1); // restriction present, motion vectors over boundaries
    ue(2); ue(1); ue(16); ue(16);
    ue(0); ue(1); // max_num_reorder_frames, max_dec_frame_buffering
    put(1);
    while (write%8) put(0);
    for (size_t i=2; i<sps.size(); ++i)
        if(!sps[i-2] && !sps[i-1] && sps[i]<=3) return false;
    data.erase(data.begin()+4,data.begin()+end);
    data.insert(data.begin()+4,sps.begin(),sps.end());
    return true;
}
} // namespace quickview
