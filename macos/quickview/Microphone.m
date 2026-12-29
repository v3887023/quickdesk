// Publish the Host's remote microphone stream through a muted process tap.
// Keeping the renderer in the Host lets ScreenCaptureKit exclude it from system sound.
#import <Foundation/Foundation.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreAudio/CATapDescription.h>
#import <CoreAudio/AudioHardwareTapping.h>
#include <stdatomic.h>
#include <poll.h>
#include <unistd.h>

static atomic_bool live;
static atomic_uint produced,consumed,underruns,dropped,callbacks;
static bool buffering;
enum { capacity=16384, frame=960 };
static int16_t ring[capacity];
static OSStatus render(AudioObjectID d,const AudioTimeStamp *t,const AudioBufferList *in,
 const AudioTimeStamp *it,AudioBufferList *out,const AudioTimeStamp *ot,void *context){
    if(!out||!out->mNumberBuffers)return noErr;
    unsigned n=UINT_MAX;
    for(unsigned i=0;i<out->mNumberBuffers;i++){
        AudioBuffer a=out->mBuffers[i];
        if(!a.mData||!a.mNumberChannels)return noErr;
        n=MIN(n,a.mDataByteSize/(sizeof(float)*a.mNumberChannels));
    }
    unsigned r=consumed,w=produced;
    if(w-r>6*frame){dropped+=w-r-2*frame;r=w-2*frame;}
    if(w-r>=2*frame)buffering=false;
    unsigned count=(live&&!buffering)?MIN(n,w-r):0;
    for(unsigned i=0;i<out->mNumberBuffers;i++){
        AudioBuffer b=out->mBuffers[i];
        float *p=b.mData;
        for(unsigned j=0;j<count;j++){
            float v=ring[(r+j)%capacity]/32768.f;
            for(unsigned ch=0;ch<b.mNumberChannels;ch++)*p++=v;
        }
        memset(p,0,b.mDataByteSize-count*sizeof(float)*b.mNumberChannels);
    }
    if(!buffering&&count<n){buffering=true;underruns++;}
    consumed=r+count;
    callbacks++;
    return noErr;
}
static AudioObjectID query(AudioObjectPropertySelector s,UInt32 n,void *key){
    AudioObjectPropertyAddress prop={s,kAudioObjectPropertyScopeGlobal,0};
    AudioObjectID id=0;UInt32 size=sizeof id;
    return AudioObjectGetPropertyData(kAudioObjectSystemObject,&prop,n,key,&size,&id)?0:id;
}
static bool validFormat(AudioDeviceID device,AudioObjectPropertyScope scope){
    AudioObjectPropertyAddress p={kAudioDevicePropertyStreamFormat,scope,0};
    AudioStreamBasicDescription fmt={0};UInt32 n=sizeof fmt;
    return !AudioObjectGetPropertyData(device,&p,0,NULL,&n,&fmt)&&fmt.mFormatID==kAudioFormatLinearPCM&&
        fmt.mChannelsPerFrame&&fmt.mSampleRate==48000&&fmt.mBitsPerChannel==32&&(fmt.mFormatFlags&kAudioFormatFlagIsFloat);
}
static void pump(int input, AudioObjectID tap, AudioObjectID device, AudioObjectID speaker){
    int16_t pcm[frame];size_t used=0;
    unsigned check=0,last=0;
    for (;;) {
        struct pollfd p={input,POLLIN,0};
        if(poll(&p,1,3000)<=0||(p.revents&(POLLERR|POLLHUP|POLLNVAL)))break;
        ssize_t n=read(input,(char *)pcm+used,sizeof(pcm)-used);
        if(n<=0)break;
        used+=n;
        if(used!=sizeof(pcm))continue;
        used=0;
        if(check++%25==0){
            AudioObjectPropertyAddress a={kAudioTapPropertyFormat,kAudioObjectPropertyScopeGlobal,0};
            if(!AudioObjectHasProperty(tap,&a)||!validFormat(device,kAudioDevicePropertyScopeInput)||
               !validFormat(speaker,kAudioDevicePropertyScopeOutput)||
               query(kAudioHardwarePropertyDefaultOutputDevice,0,NULL)!=speaker||
               (last&&last==callbacks))break;
            last=callbacks;
        }
        unsigned w=produced;
        if(w-consumed>capacity-frame){dropped+=frame;continue;}
        for(unsigned i=0;i<frame;i++)ring[(w+i)%capacity]=pcm[i];
        produced=w+frame;
    }
}
#define TRY(x) if((err=(x))){fprintf(stderr,"mic " #x " status=%d\n",err);break;}
API_AVAILABLE(macos(14.2))
static void publish(int input){
    consumed=produced=underruns=dropped=callbacks=0;
    buffering=true;
    AudioObjectID speaker=query(kAudioHardwarePropertyDefaultOutputDevice,0,NULL);
    if(!speaker||!validFormat(speaker,kAudioDevicePropertyScopeOutput)){
        fprintf(stderr,"mic requires a 48 kHz Float32 output device\n");
        return;
    }
    AudioObjectID tap=0,device=0;
    AudioDeviceIOProcID io=NULL;
    CATapDescription *desc=nil;
    OSStatus err=0;
    do{
        // Start with zeros. Only expose a stream once the exclusive-to-this-PID
        // mute and the single-channel input have both been established.
        TRY(AudioDeviceCreateIOProcID(speaker,render,NULL,&io))
        TRY(AudioDeviceStart(speaker,io))
        pid_t pid=getpid();
        AudioObjectID proc=query(kAudioHardwarePropertyTranslatePIDToProcessObject,sizeof(pid),&pid);
        if(!proc)break;
        desc=[[CATapDescription alloc] initMonoMixdownOfProcesses:@[@(proc)]];
        desc.name=@"QuickDesk Microphone · Remote";
        desc.privateTap=NO;desc.muteBehavior=CATapMuted;
        if(@available(macOS 26.0,*)){
            if([desc respondsToSelector:NSSelectorFromString(@"setProcessRestoreEnabled:")])
                [desc setValue:@NO forKey:@"processRestoreEnabled"];
        }
        TRY(AudioHardwareCreateProcessTap(desc,&tap))
        NSDictionary *opt=@{@kAudioAggregateDeviceNameKey:@"QuickDesk Microphone",
            @kAudioAggregateDeviceUIDKey:@"com.quickdesk.dev.remote-microphone.v1",
            @kAudioAggregateDeviceIsPrivateKey:@NO,
            @kAudioAggregateDeviceTapListKey:@[@{@kAudioSubTapUIDKey:desc.UUID.UUIDString,@kAudioSubTapDriftCompensationKey:@YES}]};
        TRY(AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)opt,&device))
        for(int i=0;i<40&&!validFormat(device,kAudioDevicePropertyScopeInput);i++)usleep(20000);
        if(!validFormat(device,kAudioDevicePropertyScopeInput))break;
        live=true;
        pump(input,tap,device,speaker);
        live=false;
    }while(0);
    if(io){AudioDeviceStop(speaker,io);AudioDeviceDestroyIOProcID(speaker,io);}
    OSStatus removed=device?AudioHardwareDestroyAggregateDevice(device):0;
    OSStatus released=tap?AudioHardwareDestroyProcessTap(tap):0;
    fprintf(stderr,"MIC stop callbacks=%u underruns=%u skipped=%u remove=%d tap=%d\n",
        (unsigned)callbacks,(unsigned)underruns,(unsigned)dropped,removed,released);
}
void runQuickDeskMicrophone(int input) {
    @autoreleasepool {
        if (@available(macOS 14.2, *))
            publish(input);
        close(input);
    }
}
