//! Platform boundary for permissions, private storage and system navigation.
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("No application data directory is available.")]
    NoDataDirectory,
    #[error("Android application has not been initialized.")]
    NotInitialized,
    #[cfg(target_os = "android")]
    #[error("Android API error: {0}")]
    Android(#[from] jni::errors::Error),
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

/// Latest bottom navigation inset in logical pixels, if the platform supplies
/// one. Android refreshes it on the Java UI thread without blocking the caller;
/// poll again after initial layout and when navigation/lifecycle state changes.
#[cfg(not(target_os = "android"))]
pub fn navigation_bar_inset_logical() -> Result<Option<f32>, PlatformError> {
    Ok(None)
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use jni::{
        JNIEnv, JavaVM,
        objects::{JObject, JString, JValue},
    };
    use std::sync::Mutex;

    static APP: Mutex<Option<android_activity::AndroidApp>> = Mutex::new(None);
    static ASYNC_ERROR: Mutex<Option<String>> = Mutex::new(None);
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

    /// Return the latest bottom navigation inset in logical pixels and enqueue
    /// a refresh. Until the decor view has insets, this returns `Ok(None)`.
    /// A Slint timer can poll this without blocking either native or Java UI.
    pub fn navigation_bar_inset_logical() -> Result<Option<f32>, PlatformError> {
        let app = APP
            .lock()
            .ok()
            .and_then(|app| app.clone())
            .ok_or(PlatformError::NotInitialized)?;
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
            // Android View objects are owned by the Java main thread, including
            // reads. JNI locals stay inside its callback and local reference
            // frame; only the resulting number crosses the thread boundary.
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
            let result = env.with_local_frame(24, |env| -> Result<_, PlatformError> {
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
            });
            // A failed optional UI query must not leave a pending Java exception
            // that could disrupt later platform callbacks on the same thread.
            if result.is_err() && env.exception_check()? {
                env.exception_clear()?;
            }
            result
        })
    }

    // android-activity owns the VM and activity throughout android_main. The
    // borrowed activity is never freed and every thread is attached via JavaVM.
    fn with_activity<T>(
        f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<T, PlatformError>,
    ) -> Result<T, PlatformError> {
        let context = ndk_context::android_context();
        let vm = unsafe { JavaVM::from_raw(context.vm().cast())? };
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { JObject::from_raw(context.context().cast()) };
        f(&mut env, &activity)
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
        let app = APP
            .lock()
            .ok()
            .and_then(|app| app.clone())
            .ok_or(PlatformError::NotInitialized)?;
        app.run_on_java_main_thread(Box::new(|| {
            if let Err(error) = request_on_java_thread()
                && let Ok(mut message) = ASYNC_ERROR.lock()
            {
                *message = Some(error.to_string());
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
}

#[cfg(target_os = "android")]
pub use android::*;
