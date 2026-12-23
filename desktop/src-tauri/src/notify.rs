//! The one notification that Spool shows on a Mac, and what a person does with it.
//! Elsewhere, and in tests, there is none. A test says what macOS would answer.
use serde_json::Value;

/// Whether macOS shows it: "allowed", "denied" or "ask" while nobody has decided.
/// It is "unsigned" for an app whose signature changes with every version, since
/// macOS would ask again after each update, and "none" where there is nothing to ask.
pub fn state() -> &'static str {
    native::state()
}

/// Let macOS ask the person. It does that only once, so only their own click comes here.
pub fn ask() {
    native::ask();
}

/// Show it instead of the one before.
pub fn show(notice: &Value) {
    native::show(notice);
}

pub fn clear() {
    native::clear();
}

/// `chosen` gets what a person did: the entries, and their answer if it was one.
#[cfg(all(feature = "window", target_os = "macos"))]
pub fn start(chosen: impl Fn(String, Option<String>) + Send + Sync + 'static) {
    native::start(Box::new(chosen));
}

#[cfg(all(feature = "window", target_os = "macos"))]
mod native {
    use block2::{Block, RcBlock};
    use objc2::{
        AnyThread, define_class, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool, NSObject},
    };
    use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSSet, NSString, ns_string};
    use serde_json::Value;
    use std::{
        process::Command,
        sync::{OnceLock, mpsc},
        time::Duration,
    };

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    const ALERT: usize = 1 << 2;
    /// In the list of Notification Center, without a banner.
    const LIST: usize = 1 << 3;
    /// A locked Mac has to be unlocked for it.
    const UNLOCKED: usize = 1;

    pub type Chosen = Box<dyn Fn(String, Option<String>) + Send + Sync>;
    static CHOSEN: OnceLock<Chosen> = OnceLock::new();

    fn class(name: &std::ffi::CStr) -> &'static AnyClass {
        AnyClass::get(name).expect("a class of UserNotifications")
    }

    /// Outside of an app, macOS ends a process that asks for it.
    fn center() -> Option<Retained<AnyObject>> {
        let bundle = NSBundle::mainBundle();
        bundle.bundleIdentifier()?;
        if !bundle.bundlePath().to_string().ends_with(".app") {
            return None;
        }
        // SAFETY: it takes nothing and returns the one object of this class.
        Some(unsafe {
            msg_send![
                class(c"UNUserNotificationCenter"),
                currentNotificationCenter
            ]
        })
    }

    /// Whether the next version of the app is the same one to macOS.
    fn lasts() -> bool {
        static LASTS: OnceLock<bool> = OnceLock::new();
        *LASTS.get_or_init(|| {
            let app = NSBundle::mainBundle().bundlePath().to_string();
            let mut command = Command::new("/usr/bin/codesign");
            let out = command
                .args(["--display", "--requirements", "-", &app])
                .output();
            out.is_ok_and(|out| super::lasts(&String::from_utf8_lossy(&out.stdout)))
        })
    }

    pub fn state() -> &'static str {
        let Some(center) = center() else {
            return "none";
        };
        if !lasts() {
            return "unsigned";
        }
        let (send, status) = mpsc::channel();
        let read = RcBlock::new(move |settings: *mut AnyObject| {
            // SAFETY: macOS passes its settings, and this is a number of them.
            let status: isize = unsafe { msg_send![settings, authorizationStatus] };
            let _ = send.send(status);
        });
        // SAFETY: the block has the signature that this method asks for.
        let () =
            unsafe { msg_send![&center, getNotificationSettingsWithCompletionHandler: &*read] };
        match status.recv_timeout(Duration::from_secs(2)) {
            Ok(0) => "ask",
            Ok(1) => "denied",
            Ok(_) => "allowed",
            Err(_) => "none",
        }
    }

    pub fn ask() {
        let Some(center) = center() else { return };
        // The window asks for the state again and shows what became of it.
        let done = RcBlock::new(|_: Bool, _: *mut AnyObject| {});
        // SAFETY: the block has the signature that this method asks for.
        unsafe {
            msg_send![&center, requestAuthorizationWithOptions: ALERT, completionHandler: &*done]
        }
    }

    pub fn show(notice: &Value) {
        let Some(center) = center() else { return };
        let text = |value: &Value| NSString::from_str(value.as_str().unwrap_or_default());
        let answer = &notice["answer"];
        // SAFETY: each class and method is used as Apple describes it, with objects
        // of the kinds that it takes. A trigger of null means now.
        unsafe {
            let content: Retained<AnyObject> =
                msg_send![class(c"UNMutableNotificationContent"), new];
            let () = msg_send![&content, setTitle: &*text(&notice["title"])];
            let () = msg_send![&content, setBody: &*text(&notice["body"])];
            let ids = text(&notice["ids"]);
            let info = NSDictionary::from_slices(&[ns_string!("ids")], &[&*ids]);
            let () = msg_send![&content, setUserInfo: &*info];
            let mut kinds = vec![];
            if answer.is_object() {
                let () = msg_send![&content, setCategoryIdentifier: ns_string!("answer")];
                let action: Retained<AnyObject> = msg_send![
                    class(c"UNNotificationAction"),
                    actionWithIdentifier: &*text(&answer["id"]),
                    title: &*text(&answer["label"]),
                    options: UNLOCKED,
                ];
                let none = NSArray::<NSString>::new();
                let kind: Retained<AnyObject> = msg_send![
                    class(c"UNNotificationCategory"),
                    categoryWithIdentifier: ns_string!("answer"),
                    actions: &*NSArray::from_retained_slice(&[action]),
                    intentIdentifiers: &*none,
                    options: 0usize,
                ];
                kinds.push(kind);
            }
            let request: Retained<AnyObject> = msg_send![
                class(c"UNNotificationRequest"),
                requestWithIdentifier: ns_string!("inbox"),
                content: &*content,
                trigger: std::ptr::null::<AnyObject>(),
            ];
            let kinds: Retained<NSSet<AnyObject>> =
                msg_send![class(c"NSSet"), setWithArray: &*NSArray::from_retained_slice(&kinds)];
            let () = msg_send![&center, setNotificationCategories: &*kinds];
            // It takes them in on its own time. Once it can list them, they count.
            let target = center.clone();
            let add = RcBlock::new(move |_: *mut AnyObject| {
                let done = std::ptr::null::<Block<dyn Fn(*mut AnyObject)>>();
                let () = msg_send![&target, addNotificationRequest: &*request, withCompletionHandler: done];
            });
            msg_send![&center, getNotificationCategoriesWithCompletionHandler: &*add]
        }
    }

    pub fn clear() {
        let Some(center) = center() else { return };
        let ids = NSArray::from_slice(&[ns_string!("inbox")]);
        // SAFETY: it takes an array of strings.
        unsafe { msg_send![&center, removeDeliveredNotificationsWithIdentifiers: &*ids] }
    }

    define_class!(
        // SAFETY: NSObject asks nothing of a subclass, and there is no Drop.
        #[unsafe(super(NSObject))]
        #[name = "SpoolNotified"]
        struct Notified;

        impl Notified {
            /// Asked while Spool is in front. Its first page shows the same.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(&self, _: &AnyObject, _: &AnyObject, show: &Block<dyn Fn(usize)>) {
                show.call((LIST,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(&self, _: &AnyObject, response: &AnyObject, done: &Block<dyn Fn()>) {
                // SAFETY: macOS passes the response, and these are its parts.
                let (action, ids) = unsafe {
                    let action: Retained<NSString> = msg_send![response, actionIdentifier];
                    let shown: Retained<AnyObject> = msg_send![response, notification];
                    let request: Retained<AnyObject> = msg_send![&shown, request];
                    let content: Retained<AnyObject> = msg_send![&request, content];
                    let info: Retained<AnyObject> = msg_send![&content, userInfo];
                    let ids: Option<Retained<NSString>> =
                        msg_send![&info, objectForKey: ns_string!("ids")];
                    (action.to_string(), ids)
                };
                if let (Some(chosen), Some(ids)) = (CHOSEN.get(), ids) {
                    // macOS has names of its own for a click on the text.
                    let answer = (!action.starts_with("com.apple.")).then_some(action);
                    chosen(ids.to_string(), answer);
                }
                done.call(());
            }
        }
    );

    pub fn start(chosen: Chosen) {
        let Some(center) = center() else { return };
        if CHOSEN.set(chosen).is_err() {
            return;
        }
        // SAFETY: a plain object that answers to the two methods macOS looks for.
        unsafe {
            let notified: Retained<Notified> = msg_send![Notified::alloc(), init];
            let () = msg_send![&center, setDelegate: &*notified];
            // macOS does not keep it, so this does, for as long as the app runs.
            std::mem::forget(notified);
        }
        // What an earlier run left there may be settled.
        clear();
    }
}

/// What `codesign` says of an app that only its own bytes identify names their hash.
#[cfg_attr(not(all(feature = "window", target_os = "macos")), allow(dead_code))]
fn lasts(requirement: &str) -> bool {
    requirement.contains("designated =>") && !requirement.contains("cdhash")
}

#[cfg(not(all(feature = "window", target_os = "macos")))]
mod native {
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf};

    /// A folder in which a test says what macOS would answer, and finds what it got.
    fn folder() -> Option<PathBuf> {
        std::env::var_os("SPOOL_TEST_NOTIFY").map(PathBuf::from)
    }
    pub fn state() -> &'static str {
        let said = folder().and_then(|folder| fs::read_to_string(folder.join("state")).ok());
        let all = ["allowed", "denied", "ask", "unsigned"];
        let known = all
            .into_iter()
            .find(|state| said.as_deref() == Some(*state));
        known.unwrap_or("none")
    }
    pub fn ask() {
        if let Some(folder) = folder() {
            let _ = fs::write(folder.join("state"), "allowed");
        }
    }
    pub fn show(notice: &Value) {
        if let Some(folder) = folder() {
            let _ = fs::write(folder.join("shown"), notice.to_string());
        }
    }
    pub fn clear() {
        show(&json!(null));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_app_that_only_its_bytes_identify_does_not_last() {
        let own = "identifier \"ai.ashlr.spool\" and certificate leaf = H\"0a\"";
        assert!(super::lasts(&format!("designated => {own}\n")));
        assert!(!super::lasts(
            "# designated => cdhash H\"0a1b\" or cdhash H\"2c\"\n"
        ));
        assert!(!super::lasts(""));
    }
}
