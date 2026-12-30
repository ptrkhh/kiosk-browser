//! The functions of Kotlin's `object Core`. The app calls `start` before all but
//! `problem`, once per process.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use jni::objects::{JObject, JString, JValue};
use jni::sys::{jboolean, jdouble, jstring};
use jni::JNIEnv;

use crate::{Kiosk, Screen};

static KIOSK: OnceLock<Kiosk> = OnceLock::new();

fn text(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(String::from).unwrap_or_default()
}

fn answer(env: &JNIEnv, value: impl serde::Serialize) -> jstring {
    let json = serde_json::to_string(&value).unwrap_or_default();
    env.new_string(json)
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_start(
    mut env: JNIEnv,
    _core: JObject,
    settings: JString,
    data: JString,
    device_id: JString,
    screen: JObject,
) -> jstring {
    let (Ok(vm), Ok(screen)) = (env.get_java_vm(), env.new_global_ref(screen)) else {
        return std::ptr::null_mut();
    };
    let command: Screen = Arc::new(move |name, url| {
        let Ok(mut env) = vm.attach_current_thread_as_daemon() else {
            return;
        };
        // A frame of its own: this thread never returns to Java, which would free the strings.
        let _ = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
            let (name, url) = (env.new_string(name)?, env.new_string(url)?);
            let arguments = [JValue::Object(&name), JValue::Object(&url)];
            let signature = "(Ljava/lang/String;Ljava/lang/String;)V";
            env.call_method(&screen, "command", signature, &arguments)?;
            Ok(())
        });
    });
    let settings = PathBuf::from(text(&mut env, &settings));
    let data = PathBuf::from(text(&mut env, &data));
    let device_id = text(&mut env, &device_id);
    let (kiosk, view) = Kiosk::start(&settings, &data, &device_id, command);
    let _ = KIOSK.set(kiosk);
    answer(&env, view)
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_problem(
    mut env: JNIEnv,
    _core: JObject,
    ini: JString,
) -> jstring {
    let ini = PathBuf::from(text(&mut env, &ini));
    env.new_string(crate::problem(&ini).unwrap_or_default())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_event(
    mut env: JNIEnv,
    _core: JObject,
    name: JString,
) {
    let name = text(&mut env, &name);
    if let Some(kiosk) = KIOSK.get() {
        kiosk.event(&name);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_allowed(
    mut env: JNIEnv,
    _core: JObject,
    url: JString,
    main_frame: jboolean,
) -> jboolean {
    let url = text(&mut env, &url);
    KIOSK
        .get()
        .is_some_and(|kiosk| kiosk.allowed(&url, main_frame != 0)) as jboolean
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_tap(
    _env: JNIEnv,
    _core: JObject,
    x: jdouble,
    y: jdouble,
    width: jdouble,
    height: jdouble,
) -> jboolean {
    KIOSK
        .get()
        .is_some_and(|kiosk| kiosk.tap(x, y, width, height)) as jboolean
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_verifyPin(
    mut env: JNIEnv,
    _core: JObject,
    pin: JString,
) -> jstring {
    let pin = text(&mut env, &pin);
    answer(&env, KIOSK.get().map(|kiosk| kiosk.verify_pin(&pin)))
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_log(
    mut env: JNIEnv,
    _core: JObject,
    kind: JString,
    detail: JString,
) {
    let (kind, detail) = (text(&mut env, &kind), text(&mut env, &detail));
    if let Some(kiosk) = KIOSK.get() {
        kiosk.log(&kind, &detail);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_ptrkhh_kiosk_Core_stop(_env: JNIEnv, _core: JObject) {
    if let Some(kiosk) = KIOSK.get() {
        kiosk.stop();
    }
}
