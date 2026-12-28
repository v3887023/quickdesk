static inline int16_t floatToI16(float v) {
    float s = v * 32767.0f;
    if (s > 32767.0f) s = 32767.0f;
    if (s < -32768.0f) s = -32768.0f;
    return (int16_t)lrintf(s);
}
// Negotiated audio messages use the high bit of the existing frame length.
// Payload is interleaved 48 kHz stereo Float32 (header[1]=0) or Int16 (header[1]=1) LE PCM.
static int silentAudioRuns = 0;
static void sendSystemAudio(CMSampleBufferRef sample) {
    if (atomic_load(&audioMuted))
        return;
    const AudioStreamBasicDescription *format = CMAudioFormatDescriptionGetStreamBasicDescription(
        CMSampleBufferGetFormatDescription(sample));
    const CMItemCount frames = CMSampleBufferGetNumSamples(sample);
    if (!format || format->mFormatID != kAudioFormatLinearPCM || format->mSampleRate != 48000 ||
        format->mChannelsPerFrame != 2 || format->mBitsPerChannel != 32 ||
        !(format->mFormatFlags & kAudioFormatFlagIsFloat) || (format->mFormatFlags & kAudioFormatFlagIsBigEndian) ||
        frames <= 0 || frames > 4800)
        return;

    BOOL planar = (format->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    struct {
        UInt32 mNumberBuffers;
        AudioBuffer mBuffers[2];
    } lists;
    CMBlockBufferRef backing = NULL;
    size_t listSize = planar ? sizeof(lists) : sizeof(AudioBufferList);
    OSStatus status = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sample, NULL, (AudioBufferList *)&lists, listSize, NULL, NULL,
        kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment, &backing);
    if (status != noErr || !backing)
        return;

    size_t bytes = (size_t)frames * sizeof(float);
    if ((planar && lists.mNumberBuffers == 2 && lists.mBuffers[0].mData && lists.mBuffers[1].mData &&
         lists.mBuffers[0].mDataByteSize >= bytes && lists.mBuffers[1].mDataByteSize >= bytes) ||
        (!planar && lists.mNumberBuffers == 1 && lists.mBuffers[0].mData && lists.mBuffers[0].mDataByteSize >= bytes * 2)) {
        float peak = 0.0f;
        if (planar) {
            const float *left = lists.mBuffers[0].mData;
            const float *right = lists.mBuffers[1].mData;
            for (CMItemCount i = 0; i < frames; i++) {
                float a = fabsf(left[i]), b = fabsf(right[i]);
                if (a > peak) peak = a;
                if (b > peak) peak = b;
            }
        } else {
            const float *src = lists.mBuffers[0].mData;
            for (CMItemCount i = 0; i < frames * 2; i++) {
                float a = fabsf(src[i]);
                if (a > peak) peak = a;
            }
        }
        if (peak < 0.0005f) {
            if (++silentAudioRuns > 12) {
                CFRelease(backing);
                return;
            }
        } else {
            silentAudioRuns = 0;
        }

        if (cursorStreamEnabled) {
            size_t payloadBytes = (size_t)frames * 2 * sizeof(int16_t);
            uint32_t header[4] = {htonl(0x80000000u | (uint32_t)payloadBytes), htonl(1), 0, 0};
            NSMutableData *packet = [NSMutableData dataWithLength:sizeof(header) + payloadBytes];
            memcpy(packet.mutableBytes, header, sizeof(header));
            int16_t *out = (int16_t *)((uint8_t *)packet.mutableBytes + sizeof(header));
            if (planar) {
                const float *left = lists.mBuffers[0].mData;
                const float *right = lists.mBuffers[1].mData;
                for (CMItemCount i = 0; i < frames; i++) {
                    out[2 * i] = floatToI16(left[i]);
                    out[2 * i + 1] = floatToI16(right[i]);
                }
            } else {
                const float *src = lists.mBuffers[0].mData;
                for (CMItemCount i = 0; i < frames * 2; i++) {
                    out[i] = floatToI16(src[i]);
                }
            }
            writeAll(packet.bytes, packet.length);
        } else {
            uint32_t header[4] = {htonl(0x80000000u | (uint32_t)(bytes * 2)), 0, 0, 0};
            NSMutableData *packet = [NSMutableData dataWithLength:sizeof(header) + bytes * 2];
            memcpy(packet.mutableBytes, header, sizeof(header));
            float *out = (float *)((uint8_t *)packet.mutableBytes + sizeof(header));
            if (planar) {
                const float *left = lists.mBuffers[0].mData;
                const float *right = lists.mBuffers[1].mData;
                for (CMItemCount i = 0; i < frames; i++) {
                    out[2 * i] = left[i];
                    out[2 * i + 1] = right[i];
                }
            } else {
                memcpy(out, lists.mBuffers[0].mData, bytes * 2);
            }
            writeAll(packet.bytes, packet.length);
        }
    }
    CFRelease(backing);
}
