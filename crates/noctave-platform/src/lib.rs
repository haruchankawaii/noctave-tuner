//! Minimal platform boundary: permission and application-private paths only.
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

    pub fn initialize(app: android_activity::AndroidApp) {
        if let Ok(mut current) = APP.lock() {
            *current = Some(app);
        }
    }
    pub fn take_async_error() -> Option<String> {
        ASYNC_ERROR.lock().ok().and_then(|mut error| error.take())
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
            if let Err(error) = request_on_java_thread() {
                if let Ok(mut message) = ASYNC_ERROR.lock() {
                    *message = Some(error.to_string());
                }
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
