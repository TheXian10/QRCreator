//! Elegir una imagen del teléfono (para el logo o para leer un código QR).
//!
//! - **iPhone/iPad**: se abre el selector del sistema, Fotos (`UIImagePickerController`) o
//!   Archivos (`UIDocumentPickerViewController`). Ninguno de los dos necesita permiso: el
//!   sistema solo entrega la imagen que la persona elige.
//! - **Android**: la app no tiene código Java propio y no puede recibir la respuesta del
//!   selector del sistema, así que pide el permiso de leer fotos (como hace cualquier app
//!   de galería) y la interfaz muestra las fotos y capturas del teléfono para elegir una.
//! - **Escritorio**: se usa el cuadro de diálogo normal (ver `platform::pick_open`).
//!
//! La imagen elegida se copia a la carpeta de la app y se recoge con [`take_picked`].

use std::path::PathBuf;
use std::sync::Mutex;

/// Imagen que eligió la persona y que la interfaz aún no ha usado.
static PICKED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Devuelve (y olvida) la imagen elegida en el selector del sistema, si hay una nueva.
pub fn take_picked() -> Option<PathBuf> {
    PICKED.lock().ok()?.take()
}

/// Copia la imagen elegida a la carpeta de la app (la original puede borrarse pronto).
#[allow(dead_code)]
fn keep(src: &std::path::Path) {
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_lowercase();
    let dst = crate::platform::sub_dir("Elegidas").join(format!("imagen-elegida.{ext}"));
    let path = if std::fs::copy(src, &dst).is_ok() { dst } else { src.to_path_buf() };
    if let Ok(mut p) = PICKED.lock() {
        *p = Some(path);
    }
}

/// Dónde buscar la imagen en el iPhone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// La fototeca (fotos y capturas de pantalla).
    Photos,
    /// La app Archivos (iCloud Drive, «En mi iPhone»…).
    Files,
}

/// `true` si este sistema abre su propio selector de imágenes (iPhone/iPad).
pub const SYSTEM_PICKER: bool = cfg!(target_os = "ios");

/// Abre el selector del sistema (solo iPhone/iPad; en otros sistemas no hace nada).
pub fn open_system_picker(source: Source) {
    #[cfg(target_os = "ios")]
    ios::present(source);
    let _ = source;
}

// ───────────────────────────────────────────────────────────── iPhone / iPad

#[cfg(target_os = "ios")]
#[allow(deprecated)]
mod ios {
    use super::{keep, Source};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{declare_class, msg_send_id, mutability, ClassType, DeclaredClass};
    use objc2_foundation::{MainThreadMarker, NSArray, NSDictionary, NSString, NSURL};
    use objc2_ui_kit::{
        UIApplication, UIDocumentPickerDelegate, UIDocumentPickerMode, UIDocumentPickerViewController,
        UIImagePickerController, UIImagePickerControllerDelegate, UIImagePickerControllerImageURL,
        UIImagePickerControllerSourceType, UINavigationControllerDelegate, UIViewController,
    };
    use std::cell::RefCell;

    declare_class!(
        /// Recibe la respuesta de los selectores de Fotos y de Archivos.
        pub struct PickerDelegate;

        unsafe impl ClassType for PickerDelegate {
            type Super = NSObject;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "QRCreatorPickerDelegate";
        }

        impl DeclaredClass for PickerDelegate {}

        unsafe impl NSObjectProtocol for PickerDelegate {}

        unsafe impl UIDocumentPickerDelegate for PickerDelegate {
            #[method(documentPicker:didPickDocumentsAtURLs:)]
            fn did_pick_documents(&self, _picker: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
                if let Some(url) = unsafe { urls.firstObject() } {
                    if let Some(path) = unsafe { url.path() } {
                        keep(std::path::Path::new(&path.to_string()));
                    }
                }
            }
        }

        unsafe impl UINavigationControllerDelegate for PickerDelegate {}

        unsafe impl UIImagePickerControllerDelegate for PickerDelegate {
            #[method(imagePickerController:didFinishPickingMediaWithInfo:)]
            fn did_pick_image(&self, picker: &UIImagePickerController, info: &NSDictionary<NSString, AnyObject>) {
                let key: &NSString = unsafe { UIImagePickerControllerImageURL };
                if let Some(obj) = info.get(key) {
                    // El valor de esta clave es siempre un NSURL.
                    let url: &NSURL = unsafe { &*(obj as *const AnyObject as *const NSURL) };
                    if let Some(path) = unsafe { url.path() } {
                        keep(std::path::Path::new(&path.to_string()));
                    }
                }
                unsafe { picker.dismissViewControllerAnimated_completion(true, None) };
            }

            #[method(imagePickerControllerDidCancel:)]
            fn did_cancel(&self, picker: &UIImagePickerController) {
                unsafe { picker.dismissViewControllerAnimated_completion(true, None) };
            }
        }
    );

    impl PickerDelegate {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            unsafe { msg_send_id![super(this), init] }
        }
    }

    thread_local! {
        /// El delegado debe seguir vivo mientras el selector está abierto.
        static DELEGATE: RefCell<Option<Retained<PickerDelegate>>> = const { RefCell::new(None) };
    }

    /// El controlador que está delante (sobre él se presenta el selector).
    fn top_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
        let app = UIApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        let window = unsafe { app.keyWindow() }?;
        let mut vc = window.rootViewController()?;
        while let Some(next) = unsafe { vc.presentedViewController() } {
            vc = next;
        }
        Some(vc)
    }

    pub fn present(source: Source) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(top) = top_controller(mtm) else { return };
        let delegate = DELEGATE.with(|d| d.borrow_mut().get_or_insert_with(|| PickerDelegate::new(mtm)).clone());
        unsafe {
            match source {
                Source::Photos => {
                    let picker = UIImagePickerController::new(mtm);
                    picker.setSourceType(UIImagePickerControllerSourceType::PhotoLibrary);
                    let obj: &AnyObject = &delegate;
                    picker.setDelegate(Some(obj));
                    top.presentViewController_animated_completion(&picker, true, None);
                }
                Source::Files => {
                    let types = NSArray::from_vec(vec![NSString::from_str("public.image")]);
                    let picker = UIDocumentPickerViewController::initWithDocumentTypes_inMode(
                        mtm.alloc(),
                        &types,
                        UIDocumentPickerMode::Import,
                    );
                    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                    top.presentViewController_animated_completion(&picker, true, None);
                }
            }
        }
    }
}

// ───────────────────────────────────────────────────────────── Android

/// Permiso para leer fotos y acceso a las imágenes del teléfono (Android).
#[cfg(target_os = "android")]
pub mod android {
    use jni::objects::{JObject, JValue};
    use jni::JavaVM;
    use std::path::PathBuf;

    /// Ejecuta `f` con el entorno de Java y la actividad de la app.
    fn with_env<R>(f: impl FnOnce(&mut jni::JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
        let app = crate::platform::android_app()?;
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }.ok()?;
        let mut env = vm.attach_current_thread_permanently().ok()?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
        let r = f(&mut env, &activity);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        r.ok()
    }

    /// Versión de Android (nivel de API).
    fn sdk_int() -> i32 {
        with_env(|env, _| env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()).unwrap_or(30)
    }

    /// El permiso que hay que pedir en esta versión de Android.
    fn permission() -> &'static str {
        if sdk_int() >= 33 {
            "android.permission.READ_MEDIA_IMAGES"
        } else {
            "android.permission.READ_EXTERNAL_STORAGE"
        }
    }

    /// ¿Ya dio la persona permiso para leer sus fotos?
    pub fn has_permission() -> bool {
        let name = permission();
        with_env(|env, act| {
            let s = env.new_string(name)?;
            let r = env.call_method(act, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&s)])?.i()?;
            Ok(r == 0)
        })
        .unwrap_or(false)
    }

    /// Muestra el aviso del sistema para pedir el permiso de leer fotos.
    pub fn request_permission() {
        let name = permission();
        let _ = with_env(|env, act| {
            let arr = env.new_object_array(1, "java/lang/String", JObject::null())?;
            let s = env.new_string(name)?;
            env.set_object_array_element(&arr, 0, s)?;
            env.call_method(act, "requestPermissions", "([Ljava/lang/String;I)V", &[JValue::Object(&arr), JValue::Int(7)])?;
            Ok(())
        });
    }

    /// Fotos y capturas del teléfono (cámara, capturas, descargas, imágenes…), las más
    /// nuevas primero.
    pub fn device_images() -> Vec<PathBuf> {
        let roots = ["/storage/emulated/0/DCIM", "/storage/emulated/0/Pictures", "/storage/emulated/0/Download", "/storage/emulated/0/Documents"];
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
        fn walk(dir: &std::path::Path, depth: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.starts_with('.') {
                    continue;
                }
                if p.is_dir() {
                    if depth < 3 {
                        walk(&p, depth + 1, out);
                    }
                } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if matches!(ext.to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") {
                        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                        out.push((t, p));
                    }
                }
            }
        }
        for r in roots {
            walk(std::path::Path::new(r), 0, &mut found);
        }
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.truncate(400);
        found.into_iter().map(|(_, p)| p).collect()
    }
}
