// The About page owns the UI. Sparkle calls this driver on the main thread.
// Never accept a different release if Latest changes after the user's click.
#import <Sparkle/Sparkle.h>

typedef NS_ENUM(int, Phase) { Failed, Downloading, Extracting, Ready, Installing };
@interface OtterDriver : NSObject <SPUUserDriver, SPUUpdaterDelegate>
@property(nonatomic) SPUUpdater *updater;
@property(nonatomic, copy) NSString *version, *package;
@property(nonatomic) uint64_t size, received;
@property(nonatomic) Phase phase;
@property(nonatomic, copy) void (^cancel)(void);
@property(nonatomic, copy) void (^install)(SPUUserUpdateChoice);
@end

@implementation OtterDriver
- (BOOL)updater:(SPUUpdater *)updater mayPerformUpdateCheck:(SPUUpdateCheck)check error:(NSError **)error {
    return check == SPUUpdateCheckUpdates && self.phase == Downloading;
}
- (void)showUpdatePermissionRequest:(SPUUpdatePermissionRequest *)request reply:(void (^)(SUUpdatePermissionResponse *))reply {
    reply([[SUUpdatePermissionResponse alloc] initWithAutomaticUpdateChecks:NO sendSystemProfile:NO]);
}
- (void)showUserInitiatedUpdateCheckWithCancellation:(void (^)(void))cancel { self.cancel = cancel; }
- (void)showUpdateFoundWithAppcastItem:(SUAppcastItem *)item state:(SPUUserUpdateState *)state reply:(void (^)(SPUUserUpdateChoice))reply {
    self.cancel = nil;
    if (self.phase != Downloading || !state.userInitiated || item.informationOnlyUpdate ||
        item.signingValidationStatus != SPUAppcastSigningValidationStatusSucceeded ||
        ![item.versionString isEqual:self.version] || ![item.fileURL.absoluteString isEqual:self.package] || item.contentLength != self.size) {
        self.phase = Failed;
        reply(state.stage == SPUUserUpdateStageInstalling ? SPUUserUpdateChoiceSkip : SPUUserUpdateChoiceDismiss);
    } else if (state.stage == SPUUserUpdateStageInstalling) {
        self.install = reply;
        self.phase = Ready;
    } else {
        reply(SPUUserUpdateChoiceInstall);
    }
}
- (void)showUpdateReleaseNotesWithDownloadData:(SPUDownloadData *)data {}
- (void)showUpdateReleaseNotesFailedToDownloadWithError:(NSError *)error {}
- (void)showUpdateNotFoundWithError:(NSError *)error acknowledgement:(void (^)(void))ack { self.phase = Failed; ack(); }
- (void)showUpdaterError:(NSError *)error acknowledgement:(void (^)(void))ack {
    NSLog(@"Otter update failed: %@", error.localizedDescription);
    self.phase = Failed;
    ack();
}
- (void)showDownloadInitiatedWithCancellation:(void (^)(void))cancel {
    if (self.phase == Failed) { cancel(); return; }
    self.cancel = cancel;
}
- (void)showDownloadDidReceiveExpectedContentLength:(uint64_t)length {}
- (void)showDownloadDidReceiveDataOfLength:(uint64_t)length { self.received += length; }
- (void)showDownloadDidStartExtractingUpdate { self.cancel = nil; self.phase = Extracting; }
- (void)showExtractionReceivedProgress:(double)progress {}
- (void)showReadyToInstallAndRelaunch:(void (^)(SPUUserUpdateChoice))reply {
    self.install = reply;
    self.phase = Ready;
}
- (void)showInstallingUpdateWithApplicationTerminated:(BOOL)terminated retryTerminatingApplication:(void (^)(void))retry {}
- (void)showUpdateInstalledAndRelaunched:(BOOL)relaunched acknowledgement:(void (^)(void))ack { ack(); }
- (void)dismissUpdateInstallation {
    self.install = nil;
    self.cancel = nil;
    self.phase = Failed;
}
@end

static OtterDriver *driver;
bool otter_sparkle_start(const char *version, const char *package, uint64_t size) {
    if (driver.updater.sessionInProgress) return false;
    if (!driver) {
        NSBundle *bundle = NSBundle.mainBundle;
        if (![bundle.bundleIdentifier isEqual:@"com.iuxt.otter"]) return false;
        driver = [OtterDriver new];
        driver.updater = [[SPUUpdater alloc] initWithHostBundle:bundle applicationBundle:bundle userDriver:driver delegate:driver];
        NSError *error = nil;
        if (![driver.updater startUpdater:&error]) {
            NSLog(@"Cannot start Sparkle: %@", error.localizedDescription);
            driver = nil;
            return false;
        }
    }
    if (!driver.updater.canCheckForUpdates) return false;
    driver.version = [NSString stringWithUTF8String:version];
    driver.package = [NSString stringWithUTF8String:package];
    driver.size = size;
    driver.received = 0;
    driver.phase = Downloading;
    [driver.updater checkForUpdates];
    return true;
}

int otter_sparkle_poll(uint64_t *bytes, bool cancel) {
    *bytes = MIN(driver.received, driver.size);
    if (cancel && driver.phase == Downloading && driver.cancel) {
        void (^stop)(void) = driver.cancel;
        driver.cancel = nil;
        driver.phase = Failed;
        stop();
    }
    return driver.phase;
}

// The only path into Sparkle's final install reply is after GPUI saved all windows.
bool otter_sparkle_finish(bool proceed) {
    if (driver.phase != Ready || !driver.install) return false;
    void (^reply)(SPUUserUpdateChoice) = driver.install;
    driver.install = nil;
    driver.phase = proceed ? Installing : Failed;
    reply(proceed ? SPUUserUpdateChoiceInstall : SPUUserUpdateChoiceSkip);
    return driver.phase == Installing;
}
