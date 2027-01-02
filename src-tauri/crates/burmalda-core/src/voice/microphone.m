#import <AVFoundation/AVFoundation.h>

// No pointers to Rust state in the completion block: the user can cancel
// dictation or quit while the system dialog is still open.
int burmalda_microphone_access(int request) {
    @autoreleasepool {
        switch ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]) {
            case AVAuthorizationStatusAuthorized:
                return 1;
            case AVAuthorizationStatusNotDetermined:
                if (request) {
                    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                                            completionHandler:^(BOOL granted) {}];
                }
                return 0;
            default:
                return -1;
        }
    }
}
