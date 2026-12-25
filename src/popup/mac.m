// This runs inside Asqu. No script, shell, environment variable or child process
// can return a successful answer on behalf of LocalAuthentication.
#import <AppKit/AppKit.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <CoreGraphics/CoreGraphics.h>

static BOOL hasDesktop(void) {
    if (![NSThread isMainThread]) return NO;
    NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
    return [session[(__bridge NSString *)kCGSessionOnConsoleKey] boolValue]
        && [session[(__bridge NSString *)kCGSessionLoginDoneKey] boolValue];
}

// Positive only after BOTH the explicit action and a fresh device-owner check.
// Keep handling AppKit events while the system owns the verification sheet.
static int verify(NSString *reason) {
    LAContext *context = [LAContext new];
    context.touchIDAuthenticationAllowableReuseDuration = 0;
    context.localizedCancelTitle = @"Cancel";
    if (![context canEvaluatePolicy:LAPolicyDeviceOwnerAuthentication error:nil]) return -1;
    __block int result = -2;
    [context evaluatePolicy:LAPolicyDeviceOwnerAuthentication localizedReason:reason
                      reply:^(BOOL ok, NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            result = ok && !error ? 1 : 0;
        });
    }];
    NSDate *end = [NSDate dateWithTimeIntervalSinceNow:60];
    while (result == -2 && [end timeIntervalSinceNow] > 0) {
        [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.05]];
    }
    [context invalidate];
    return result == 1 ? 1 : 0;
}

int asqu_verify(const char *reason) {
    @autoreleasepool {
        if (!hasDesktop()) return -1;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [NSApp activateIgnoringOtherApps:YES];
        return verify(@(reason));
    }
}

// Opening or closing the details can only change the layout. It is never
// treated as a button that can authorise the operation.
@interface AsquDetails : NSObject
@property(nonatomic, weak) NSAlert *alert;
@property(nonatomic, weak) NSScrollView *scroll;
@end
@implementation AsquDetails
- (void)toggle:(NSButton *)button {
    self.scroll.hidden = !self.scroll.hidden;
    button.title = self.scroll.hidden ? @"Show details…" : @"Hide details";
    NSView *view = self.alert.accessoryView;
    [view setFrameSize:view.fittingSize];
    [self.alert layout];
    [self.alert.window center];
}
@end

int asqu_decide(const char *heading, const char *summary, const char *advice,
                const char *details, const char *action, const char *reason) {
    @autoreleasepool {
        if (!hasDesktop()) return -1;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [NSApp activateIgnoringOtherApps:YES];

        NSAlert *alert = [NSAlert new];
        if (@available(macOS 11.0, *)) {
            NSImage *icon = [NSImage imageWithSystemSymbolName:@"checkmark.shield" accessibilityDescription:@"Asqu"];
            if (icon) alert.icon = icon;
        }
        alert.messageText = @(heading);
        alert.informativeText = @(summary);
        NSButton *leave = [alert addButtonWithTitle:@"Leave separate"];
        NSButton *proceed = [alert addButtonWithTitle:@(action)];
        proceed.keyEquivalent = @"";
        leave.keyEquivalent = @"\r";
        alert.window.defaultButtonCell = leave.cell;
        // Only fixed Asqu labels become controls. Advice is unformatted text.
        NSStackView *stack = [NSStackView stackViewWithViews:@[]];
        stack.orientation = NSUserInterfaceLayoutOrientationVertical;
        stack.alignment = NSLayoutAttributeLeading;
        stack.spacing = 8;
        CGFloat width = 402;
        NSTextField *label = [NSTextField labelWithString:@"Your AI recommends"];
        label.font = [NSFont boldSystemFontOfSize:13];
        [stack addArrangedSubview:label];
        NSTextField *note = [NSTextField wrappingLabelWithString:@(advice)];
        note.preferredMaxLayoutWidth = width;
        [note.widthAnchor constraintEqualToConstant:width].active = YES;
        [stack addArrangedSubview:note];

        __attribute__((objc_precise_lifetime)) AsquDetails *controller = [AsquDetails new];
        controller.alert = alert;
        NSButton *toggle = [NSButton buttonWithTitle:@"Show details…" target:controller action:@selector(toggle:)];
        toggle.bezelStyle = NSBezelStyleInline;
        toggle.font = [NSFont systemFontOfSize:12];
        [stack addArrangedSubview:toggle];
        NSScrollView *scroll = [NSScrollView new];
        controller.scroll = scroll;
        scroll.hasVerticalScroller = YES;
        scroll.autohidesScrollers = YES;
        scroll.borderType = NSBezelBorder;
        NSTextView *text = [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, width - 20, 130)];
        text.editable = NO;
        text.richText = NO;
        text.textContainerInset = NSMakeSize(4, 5);
        text.font = [NSFont systemFontOfSize:12];
        text.string = @(details);
        text.autoresizingMask = NSViewWidthSizable;
        text.textContainer.widthTracksTextView = YES;
        scroll.documentView = text;
        [scroll.widthAnchor constraintEqualToConstant:width].active = YES;
        [scroll.heightAnchor constraintEqualToConstant:130].active = YES;
        [stack addArrangedSubview:scroll];
        scroll.hidden = YES;
        [stack setFrameSize:stack.fittingSize];
        alert.accessoryView = stack;
        NSTimer *timer = [NSTimer timerWithTimeInterval:180 repeats:NO block:^(NSTimer * __unused t) {
            [NSApp abortModal];
        }];
        [[NSRunLoop mainRunLoop] addTimer:timer forMode:NSModalPanelRunLoopMode];
        NSModalResponse choice = [alert runModal];
        [timer invalidate];
        [alert.window orderOut:nil];
        return choice == NSAlertSecondButtonReturn ? verify(@(reason)) : 0;
    }
}
