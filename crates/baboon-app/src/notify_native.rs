//! The system's notification centre, reached through objc2.
//!
//! Only `main` calls `install`, and it answers nothing for a copy that is not running from an
//! app bundle: `UNUserNotificationCenter` raises for a process with no bundle identity. Nothing
//! here runs under test — a test must not put a banner on the user's screen or ask for their
//! permission; what the app posts and takes back is tested through `notify::Recording`.
//!
//! Permission is asked the first time something is to be shown, and the answer is kept for the
//! run. The sound is the app's own (`alerts`), so a notification stays silent. A banner is
//! shown even while the app is in front: the app only asks for one when the user is not looking
//! at what it is about.

use crate::notify::{Click, Note, Notifier};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_foundation::{NSArray, NSError, NSObject, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction, UNNotificationActionOptions,
    UNNotificationCategory, UNNotificationCategoryOptions, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::sync::{Arc, Mutex};

/// A routine's reminder carries Run Now, so it can be answered from the banner.
const DUE_CATEGORY: &str = "routine.due";
const RUN_ACTION: &str = "routine.run";

struct Ivars {
    clicks: Arc<Mutex<Vec<Click>>>,
}

define_class!(
    // The notification centre's delegate: says a banner may show, and hears the clicks.
    #[unsafe(super(NSObject))]
    #[name = "BaboonNotificationDelegate"]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            let id = response.notification().request().identifier().to_string();
            let run_now = response.actionIdentifier().to_string() == RUN_ACTION;
            if let Ok(mut clicks) = self.ivars().clicks.lock() {
                clicks.push(Click { id, run_now });
            }
            done.call(());
        }
    }
);

pub struct Native {
    clicks: Arc<Mutex<Vec<Click>>>,
    /// None until asked; then whether the user allowed notifications.
    allowed: Arc<Mutex<Option<bool>>>,
    _delegate: Retained<Delegate>,
}

fn deliver(note: &Note) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&note.title));
    content.setBody(&NSString::from_str(&note.body));
    if note.run_now {
        content.setCategoryIdentifier(&NSString::from_str(DUE_CATEGORY));
    }
    // No trigger: shown at once. The same identifier replaces the one before it.
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&note.id), &content, None);
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, None);
}

impl Notifier for Native {
    fn post(&self, note: Note) {
        let known = self.allowed.lock().ok().and_then(|allowed| *allowed);
        match known {
            Some(true) => deliver(&note),
            // Asked again after a no: it may have been allowed in System Settings since, and
            // macOS answers by itself without another prompt.
            Some(false) | None => {
                let allowed = self.allowed.clone();
                let asked = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
                    let granted = granted.as_bool();
                    if let Ok(mut allowed) = allowed.lock() {
                        *allowed = Some(granted);
                    }
                    if granted {
                        deliver(&note);
                    }
                });
                UNUserNotificationCenter::currentNotificationCenter()
                    .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &asked);
            }
        }
    }

    fn withdraw(&self, ids: &[String]) {
        let names: Vec<Retained<NSString>> = ids.iter().map(|id| NSString::from_str(id)).collect();
        let names = NSArray::from_retained_slice(&names);
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.removeDeliveredNotificationsWithIdentifiers(&names);
        center.removePendingNotificationRequestsWithIdentifiers(&names);
    }

    fn clicks(&self) -> Vec<Click> {
        self.clicks.lock().map(|mut clicks| std::mem::take(&mut *clicks)).unwrap_or_default()
    }
}

/// Takes the notification centre's delegate, so a click opens what it is about. At launch,
/// and only for an app bundle.
pub fn install() -> Option<std::rc::Rc<dyn Notifier>> {
    let executable = std::env::current_exe().ok()?;
    baboon_core::update::bundle_of(&executable)?;
    let clicks = Arc::new(Mutex::new(Vec::new()));
    let delegate: Retained<Delegate> = {
        let this = Delegate::alloc().set_ivars(Ivars { clicks: clicks.clone() });
        unsafe { msg_send![super(this), init] }
    };
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let run = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str(RUN_ACTION),
        &NSString::from_str("Run Now"),
        UNNotificationActionOptions::Foreground,
    );
    let due = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(DUE_CATEGORY),
        &NSArray::from_retained_slice(&[run]),
        &NSArray::new(),
        UNNotificationCategoryOptions::empty(),
    );
    center.setNotificationCategories(&NSSet::from_retained_slice(&[due]));
    Some(std::rc::Rc::new(Native { clicks, allowed: Arc::new(Mutex::new(None)), _delegate: delegate }))
}
