//! Calls into the app's own Java classes (gradle/app/src/main/java/si/loomfox/mobile): the
//! Keystore-sealed store, the camera's QR reader and a few questions for Android. Each call
//! attaches the current thread to the JVM for as long as it runs.

use gpui_mobile::android::jni::{activity, find_app_class, get_string, with_env};
use jni::objects::{JByteArray, JValue};
use jni::{jni_sig, jni_str};

const KEEP: &str = "si.loomfox.mobile.Keep";
const SCANNER: &str = "si.loomfox.mobile.Scanner";
const PHONE: &str = "si.loomfox.mobile.Phone";

/// A failed call's error, with the Java exception it left cleared so the next call works.
fn clear(env: &mut jni::Env, error: jni::errors::Error) -> String {
    env.exception_clear();
    error.to_string()
}

/// `Keep.read(context, name)`: the item's text, or None.
pub fn keep_read(name: &str) -> Option<String> {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, KEEP)?;
        let name = env.new_string(name).map_err(|e| e.to_string())?;
        let value = env
            .call_static_method(&class, jni_str!("read"), jni_sig!("(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;"), &[JValue::Object(&act), JValue::Object(&name)])
            .and_then(|value| value.l())
            .map_err(|e| clear(env, e))?;
        Ok((!value.is_null()).then(|| get_string(env, &value)))
    })
    .unwrap_or_else(|error| {
        log::error!("keep: {error}");
        None
    })
}

/// `Keep.write(context, name, text)`: Ok, or why it couldn't be kept.
pub fn keep_write(name: &str, text: &str) -> Result<(), String> {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, KEEP)?;
        let name = env.new_string(name).map_err(|e| e.to_string())?;
        let text = env.new_string(text).map_err(|e| e.to_string())?;
        let why = env
            .call_static_method(
                &class,
                jni_str!("write"),
                jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&act), JValue::Object(&name), JValue::Object(&text)],
            )
            .and_then(|value| value.l())
            .map_err(|e| clear(env, e))?;
        if why.is_null() { Ok(()) } else { Err(get_string(env, &why)) }
    })
}

/// Calls a static `(Activity) -> boolean` or `(Activity) -> void` method of `class`.
fn activity_call(class: &str, method: &'static jni::strings::JNIStr, sig: jni::signature::MethodSignature<'static, 'static>) -> Result<bool, String> {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, class)?;
        let value = env.call_static_method(&class, method, &sig, &[JValue::Object(&act)]).map_err(|e| clear(env, e))?;
        Ok(value.z().unwrap_or(false))
    })
}

pub fn camera_allowed() -> bool {
    activity_call(SCANNER, jni_str!("allowed"), jni_sig!("(Landroid/app/Activity;)Z")).unwrap_or(false)
}

pub fn camera_ask() {
    log_err(activity_call(SCANNER, jni_str!("ask"), jni_sig!("(Landroid/app/Activity;)V")));
}

pub fn camera_start() {
    log_err(activity_call(SCANNER, jni_str!("start"), jni_sig!("(Landroid/app/Activity;)V")));
}

pub fn camera_stop() {
    let done = with_env(|env| {
        let class = find_app_class(env, SCANNER)?;
        env.call_static_method(&class, jni_str!("stop"), jni_sig!("()V"), &[]).map_err(|e| clear(env, e))?;
        Ok(())
    });
    log_err(done.map(|()| true));
}

/// The newest camera frame since the last call: width, height and RGBA bytes.
pub fn camera_frame() -> Option<(u32, u32, Vec<u8>)> {
    with_env(|env| {
        let class = find_app_class(env, SCANNER)?;
        let value = env.call_static_method(&class, jni_str!("frame"), jni_sig!("()[B"), &[]).and_then(|value| value.l()).map_err(|e| clear(env, e))?;
        if value.is_null() {
            return Ok(None);
        }
        let array = unsafe { JByteArray::from_raw(env, value.into_raw()) };
        let bytes = env.convert_byte_array(&array).map_err(|e| e.to_string())?;
        if bytes.len() < 8 {
            return Ok(None);
        }
        let width = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let height = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let rgba = bytes[8..].to_vec();
        Ok((rgba.len() == (width * height * 4) as usize).then_some((width, height, rgba)))
    })
    .unwrap_or(None)
}

/// The text of a QR code the camera read since the last call.
pub fn camera_code() -> Option<String> {
    with_env(|env| {
        let class = find_app_class(env, SCANNER)?;
        let value = env.call_static_method(&class, jni_str!("code"), jni_sig!("()Ljava/lang/String;"), &[]).and_then(|value| value.l()).map_err(|e| clear(env, e))?;
        Ok((!value.is_null()).then(|| get_string(env, &value)))
    })
    .unwrap_or(None)
}

/// The phone's name, as the computer will list it.
pub fn phone_name() -> String {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, PHONE)?;
        let value = env
            .call_static_method(&class, jni_str!("name"), jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"), &[JValue::Object(&act)])
            .and_then(|value| value.l())
            .map_err(|e| clear(env, e))?;
        Ok(get_string(env, &value))
    })
    .ok()
    .filter(|name| !name.trim().is_empty())
    .unwrap_or_else(|| "Android phone".to_string())
}

/// A moment (Unix seconds) as this phone writes the time of day, in its own time zone and
/// 12 or 24 hour setting.
pub fn clock(seconds: u64) -> String {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, PHONE)?;
        let value = env
            .call_static_method(&class, jni_str!("clock"), jni_sig!("(Landroid/app/Activity;J)Ljava/lang/String;"), &[JValue::Object(&act), JValue::Long(seconds as i64)])
            .and_then(|value| value.l())
            .map_err(|e| clear(env, e))?;
        Ok(get_string(env, &value))
    })
    .unwrap_or_else(|_| format!("{}:{:02} UTC", seconds / 3600 % 24, seconds / 60 % 60))
}

/// How far the keyboard covers the window from the bottom, in physical pixels: the app draws
/// edge to edge, so Android doesn't shrink the window for it.
pub fn keyboard() -> f32 {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, PHONE)?;
        let value = env.call_static_method(&class, jni_str!("keyboard"), jni_sig!("(Landroid/app/Activity;)I"), &[JValue::Object(&act)]).map_err(|e| clear(env, e))?;
        Ok(value.i().unwrap_or(0) as f32)
    })
    .unwrap_or(0.0)
}

/// `Keep.wipe(activity)`: every kept file and the Keystore key that sealed them are deleted.
pub fn keep_wipe() {
    log_err(activity_call(KEEP, jni_str!("wipe"), jni_sig!("(Landroid/app/Activity;)V")));
}

pub fn alerts_ask() {
    log_err(activity_call(PHONE, jni_str!("askAlerts"), jni_sig!("(Landroid/app/Activity;)V")));
}

/// Whether Android lets Loomfox post alerts.
pub fn alerts_allowed() -> bool {
    activity_call(PHONE, jni_str!("alertsAllowed"), jni_sig!("(Landroid/app/Activity;)Z")).unwrap_or(false)
}

/// Whether the phone has any network at all. When Android can't say, it counts as online.
pub fn online() -> bool {
    activity_call(PHONE, jni_str!("online"), jni_sig!("(Landroid/app/Activity;)Z")).unwrap_or(true)
}

/// Android's alert settings for Loomfox.
pub fn alerts_settings() {
    log_err(activity_call(PHONE, jni_str!("openAlertSettings"), jni_sig!("(Landroid/app/Activity;)V")));
}

fn log_err(result: Result<bool, String>) {
    if let Err(error) = result {
        log::error!("android: {error}");
    }
}

const ALERTS: &str = "si.loomfox.mobile.Alerts";

/// `Alerts.show`: posts "{who} needs you", which opens need `need` on computer `computer`.
/// Only debug builds' test alert calls it until the computer pushes alerts.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub fn alert_show(who: &str, computer: &str, need: &str) {
    let shown = with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, ALERTS)?;
        let who = env.new_string(who).map_err(|e| e.to_string())?;
        let computer = env.new_string(computer).map_err(|e| e.to_string())?;
        let need = env.new_string(need).map_err(|e| e.to_string())?;
        env.call_static_method(
            &class,
            jni_str!("show"),
            jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
            &[JValue::Object(&act), JValue::Object(&who), JValue::Object(&computer), JValue::Object(&need)],
        )
        .map_err(|e| clear(env, e))?;
        Ok(())
    });
    if let Err(error) = shown {
        log::error!("alerts: {error}");
    }
}

/// The need an alert was tapped for, once: its computer's key and the need's key.
pub fn alert_taken() -> Option<(String, String)> {
    with_env(|env| {
        let act = activity(env)?;
        let class = find_app_class(env, ALERTS)?;
        let value = env
            .call_static_method(&class, jni_str!("take"), jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"), &[JValue::Object(&act)])
            .and_then(|value| value.l())
            .map_err(|e| clear(env, e))?;
        Ok((!value.is_null()).then(|| get_string(env, &value)))
    })
    .unwrap_or_else(|error| {
        log::error!("alerts: {error}");
        None
    })
    .and_then(|both| both.split_once('\t').map(|(computer, need)| (computer.to_string(), need.to_string())))
}
