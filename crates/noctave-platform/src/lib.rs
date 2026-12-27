//! Platform boundary for permissions, private storage, haptics, screen-awake,
//! system navigation insets, and safe external settings/URL handoff.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("No application data directory is available.")]
    NoDataDirectory,
    #[error("Android application has not been initialized.")]
    NotInitialized,
    #[error("Only HTTPS URLs can be opened externally.")]
    InvalidUrl,
    #[cfg(target_os = "android")]
    #[error("Android API error: {0}")]
    Android(#[from] jni::errors::Error),
}

pub fn validate_external_url(url: &str) -> Result<&str, PlatformError> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://")
        && trimmed.len() > "https://".len()
        && !trimmed.chars().any(char::is_whitespace)
    {
        Ok(trimmed)
    } else {
        Err(PlatformError::InvalidUrl)
    }
}

#[cfg(not(target_os = "android"))]
pub fn data_path() -> Result<PathBuf, PlatformError> {
    if let Some(path) = std::env::var_os("NOCTAVE_DATA_DIR") {
        return Ok(PathBuf::from(path).join("settings.json"));
    }
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.map(|p| p.join("NoctaveTuner/settings.json"))
        .ok_or(PlatformError::NoDataDirectory)
}

#[cfg(not(target_os = "android"))]
pub fn microphone_allowed() -> Result<bool, PlatformError> {
    Ok(true)
}

#[cfg(not(target_os = "android"))]
pub fn request_microphone() -> Result<(), PlatformError> {
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub fn take_async_error() -> Option<String> {
    None
}

/// Latest bottom navigation inset in logical pixels, if the platform supplies one.
#[cfg(not(target_os = "android"))]
pub fn navigation_bar_inset_logical() -> Result<Option<f32>, PlatformError> {
    Ok(None)
}

/// Keep the device screen awake while tuning. No-op on desktop platforms.
#[cfg(not(target_os = "android"))]
pub fn set_keep_screen_awake(_enabled: bool) {}

/// Subtle tactile tick when a string locks in tune. No-op on desktop platforms.
#[cfg(not(target_os = "android"))]
pub fn trigger_in_tune_haptic() {}

/// Open Android application settings when microphone permission was permanently denied.
#[cfg(not(target_os = "android"))]
pub fn open_app_settings() -> Result<(), PlatformError> {
    Ok(())
}

/// Open an external HTTPS URL (such as the hosted privacy policy).
#[cfg(not(target_os = "android"))]
pub fn open_url(url: &str) -> Result<(), PlatformError> {
    let _ = validate_external_url(url)?;
    Ok(())
}

/// Emit a low-frequency diagnostic log line (visible in `adb logcat -s NoctaveTuner` on Android).
#[cfg(not(target_os = "android"))]
pub fn log_info(_message: &str) {}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use jni::{
        JNIEnv, JavaVM,
        objects::{JObject, JString, JValue},
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    /// `WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON`
    const FLAG_KEEP_SCREEN_ON: i32 = 0x0000_0080;
    /// `HapticFeedbackConstants.CLOCK_TICK` (works without extra VIBRATE permission)
    const HAPTIC_CLOCK_TICK: i32 = 4;
    /// `HapticFeedbackConstants.CONFIRM` (API 30+)
    const HAPTIC_CONFIRM: i32 = 16;

    static APP: Mutex<Option<android_activity::AndroidApp>> = Mutex::new(None);
    static ASYNC_ERROR: Mutex<Option<String>> = Mutex::new(None);
    static KEEP_SCREEN_ON_STATE: AtomicBool = AtomicBool::new(false);
    static NAVIGATION_INSET: Mutex<NavigationInsetCache> = Mutex::new(NavigationInsetCache {
        value: None,
        error: None,
        pending: false,
    });

    struct NavigationInsetCache {
        value: Option<f32>,
        error: Option<PlatformError>,
        pending: bool,
    }

    pub fn initialize(app: android_activity::AndroidApp) {
        if let Ok(mut current) = APP.lock() {
            *current = Some(app);
        }
    }

    pub fn take_async_error() -> Option<String> {
        ASYNC_ERROR.lock().ok().and_then(|mut error| error.take())
    }

    fn report_async(error: PlatformError) {
        if let Ok(mut message) = ASYNC_ERROR.lock() {
            *message = Some(error.to_string());
        }
    }

    fn app_handle() -> Result<android_activity::AndroidApp, PlatformError> {
        APP.lock()
            .ok()
            .and_then(|app| app.clone())
            .ok_or(PlatformError::NotInitialized)
    }

    /// Execute a JNI closure inside a bounded local reference frame and always
    /// clear any pending Java exception before returning so ART never aborts.
    fn with_activity<T>(
        f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<T, PlatformError>,
    ) -> Result<T, PlatformError> {
        let context = ndk_context::android_context();
        let vm_ptr = context.vm();
        let activity_ptr = context.context();
        if vm_ptr.is_null() || activity_ptr.is_null() {
            return Err(PlatformError::NotInitialized);
        }
        let vm = unsafe { JavaVM::from_raw(vm_ptr.cast())? };
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { JObject::from_raw(activity_ptr.cast()) };
        let result = env.with_local_frame(24, |env| f(env, &activity));
        if result.is_err() && env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        result
    }

    pub fn navigation_bar_inset_logical() -> Result<Option<f32>, PlatformError> {
        let app = app_handle()?;
        let (cached, refresh) = {
            let mut cache = NAVIGATION_INSET
                .lock()
                .map_err(|_| PlatformError::NotInitialized)?;
            let cached = cache.error.take().map_or(Ok(cache.value), Err);
            let refresh = !cache.pending;
            cache.pending = true;
            (cached, refresh)
        };
        if refresh {
            app.run_on_java_main_thread(Box::new(|| {
                let result = navigation_inset_on_java_thread();
                if let Ok(mut cache) = NAVIGATION_INSET.lock() {
                    match result {
                        Ok(value) => {
                            cache.value = value;
                            cache.error = None;
                        }
                        Err(error) => cache.error = Some(error),
                    }
                    cache.pending = false;
                }
            }));
        }
        cached
    }

    fn navigation_inset_on_java_thread() -> Result<Option<f32>, PlatformError> {
        with_activity(|env, activity| {
            let window = env
                .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
                .l()?;
            if window.is_null() {
                return Ok(None);
            }
            let decor = env
                .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?
                .l()?;
            if decor.is_null() {
                return Ok(None);
            }
            let insets = env
                .call_method(
                    &decor,
                    "getRootWindowInsets",
                    "()Landroid/view/WindowInsets;",
                    &[],
                )?
                .l()?;
            if insets.is_null() {
                return Ok(None);
            }
            let api_level = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                .i()?;
            let bottom = if api_level >= 30 {
                let mask = env
                    .call_static_method(
                        "android/view/WindowInsets$Type",
                        "navigationBars",
                        "()I",
                        &[],
                    )?
                    .i()?;
                let navigation = env
                    .call_method(
                        &insets,
                        "getInsets",
                        "(I)Landroid/graphics/Insets;",
                        &[JValue::Int(mask)],
                    )?
                    .l()?;
                env.get_field(&navigation, "bottom", "I")?.i()?
            } else {
                env.call_method(&insets, "getSystemWindowInsetBottom", "()I", &[])?
                    .i()?
            };
            let resources = env
                .call_method(
                    activity,
                    "getResources",
                    "()Landroid/content/res/Resources;",
                    &[],
                )?
                .l()?;
            let metrics = env
                .call_method(
                    &resources,
                    "getDisplayMetrics",
                    "()Landroid/util/DisplayMetrics;",
                    &[],
                )?
                .l()?;
            let density = env.get_field(&metrics, "density", "F")?.f()?;
            Ok((density.is_finite() && density > 0.0 && bottom >= 0)
                .then_some(bottom as f32 / density))
        })
    }

    pub fn set_keep_screen_awake(enabled: bool) {
        if KEEP_SCREEN_ON_STATE.swap(enabled, Ordering::AcqRel) == enabled {
            return;
        }
        let Ok(app) = app_handle() else {
            return;
        };
        app.run_on_java_main_thread(Box::new(move || {
            let _ = with_activity(|env, activity| {
                let window = env
                    .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
                    .l()?;
                if window.is_null() {
                    return Ok(());
                }
                let method = if enabled { "addFlags" } else { "clearFlags" };
                env.call_method(&window, method, "(I)V", &[JValue::Int(FLAG_KEEP_SCREEN_ON)])?;
                Ok(())
            });
        }));
    }

    pub fn trigger_in_tune_haptic() {
        let Ok(app) = app_handle() else {
            return;
        };
        app.run_on_java_main_thread(Box::new(|| {
            let _ = with_activity(|env, activity| {
                let window = env
                    .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
                    .l()?;
                if window.is_null() {
                    return Ok(());
                }
                let decor = env
                    .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?
                    .l()?;
                if decor.is_null() {
                    return Ok(());
                }
                let api_level = env
                    .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                    .i()?;
                let code = if api_level >= 30 {
                    HAPTIC_CONFIRM
                } else {
                    HAPTIC_CLOCK_TICK
                };
                env.call_method(
                    &decor,
                    "performHapticFeedback",
                    "(I)Z",
                    &[JValue::Int(code)],
                )?;
                Ok(())
            });
        }));
    }

    pub fn microphone_allowed() -> Result<bool, PlatformError> {
        with_activity(|env, activity| {
            let permission = JObject::from(env.new_string("android.permission.RECORD_AUDIO")?);
            Ok(env
                .call_method(
                    activity,
                    "checkSelfPermission",
                    "(Ljava/lang/String;)I",
                    &[JValue::Object(&permission)],
                )?
                .i()?
                == 0)
        })
    }

    pub fn request_microphone() -> Result<(), PlatformError> {
        let app = app_handle()?;
        app.run_on_java_main_thread(Box::new(|| {
            if let Err(error) = request_on_java_thread() {
                report_async(error);
            }
        }));
        Ok(())
    }

    fn request_on_java_thread() -> Result<(), PlatformError> {
        with_activity(|env, activity| {
            let permissions = env.new_object_array(1, "java/lang/String", JObject::null())?;
            let permission = env.new_string("android.permission.RECORD_AUDIO")?;
            env.set_object_array_element(&permissions, 0, permission)?;
            let permissions = JObject::from(permissions);
            env.call_method(
                activity,
                "requestPermissions",
                "([Ljava/lang/String;I)V",
                &[JValue::Object(&permissions), JValue::Int(41)],
            )?;
            Ok(())
        })
    }

    pub fn open_app_settings() -> Result<(), PlatformError> {
        let app = app_handle()?;
        app.run_on_java_main_thread(Box::new(|| {
            let result = with_activity(|env, activity| {
                let package_obj = env
                    .call_method(activity, "getPackageName", "()Ljava/lang/String;", &[])?
                    .l()?;
                let package: String = env.get_string(&JString::from(package_obj))?.into();
                let action =
                    JObject::from(env.new_string("android.settings.APPLICATION_DETAILS_SETTINGS")?);
                let uri_text = JObject::from(env.new_string(format!("package:{package}"))?);
                let uri = env
                    .call_static_method(
                        "android/net/Uri",
                        "parse",
                        "(Ljava/lang/String;)Landroid/net/Uri;",
                        &[JValue::Object(&uri_text)],
                    )?
                    .l()?;
                let intent = env.new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;Landroid/net/Uri;)V",
                    &[JValue::Object(&action), JValue::Object(&uri)],
                )?;
                env.call_method(
                    activity,
                    "startActivity",
                    "(Landroid/content/Intent;)V",
                    &[JValue::Object(&intent)],
                )?;
                Ok(())
            });
            if let Err(error) = result {
                report_async(error);
            }
        }));
        Ok(())
    }

    pub fn open_url(url: &str) -> Result<(), PlatformError> {
        let validated = validate_external_url(url)?.to_owned();
        let app = app_handle()?;
        app.run_on_java_main_thread(Box::new(move || {
            let result = with_activity(|env, activity| {
                let action = JObject::from(env.new_string("android.intent.action.VIEW")?);
                let uri_text = JObject::from(env.new_string(&validated)?);
                let uri = env
                    .call_static_method(
                        "android/net/Uri",
                        "parse",
                        "(Ljava/lang/String;)Landroid/net/Uri;",
                        &[JValue::Object(&uri_text)],
                    )?
                    .l()?;
                let intent = env.new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;Landroid/net/Uri;)V",
                    &[JValue::Object(&action), JValue::Object(&uri)],
                )?;
                env.call_method(
                    activity,
                    "startActivity",
                    "(Landroid/content/Intent;)V",
                    &[JValue::Object(&intent)],
                )?;
                Ok(())
            });
            if let Err(error) = result {
                report_async(error);
            }
        }));
        Ok(())
    }

    pub fn data_path() -> Result<PathBuf, PlatformError> {
        with_activity(|env, activity| {
            let file = env
                .call_method(activity, "getFilesDir", "()Ljava/io/File;", &[])?
                .l()?;
            let path = JString::from(
                env.call_method(file, "getAbsolutePath", "()Ljava/lang/String;", &[])?
                    .l()?,
            );
            let path: String = env.get_string(&path)?.into();
            Ok(PathBuf::from(path).join("settings.json"))
        })
    }

    pub fn log_info(message: &str) {
        let _ = with_activity(|env, _activity| {
            let tag = JObject::from(env.new_string("NoctaveTuner")?);
            let body = JObject::from(env.new_string(message)?);
            let _ = env.call_static_method(
                "android/util/Log",
                "i",
                "(Ljava/lang/String;Ljava/lang/String;)I",
                &[JValue::Object(&tag), JValue::Object(&body)],
            )?;
            Ok(())
        });
    }
}

#[cfg(target_os = "android")]
pub use android::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_url_validation_allows_only_https() {
        assert_eq!(
            validate_external_url("https://noctave.app/privacy").unwrap(),
            "https://noctave.app/privacy"
        );
        assert!(validate_external_url("http://noctave.app/privacy").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("https://").is_err());
        assert!(validate_external_url("https://noctave.app/a b").is_err());
    }

    #[test]
    fn desktop_data_path_resolves_settings_file() {
        let path = data_path().expect("desktop data path");
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("settings.json")
        );
    }
}
