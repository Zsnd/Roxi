use super::{Bridge, error};
use jni::{
    JNIEnv,
    objects::{JObject, JString},
    sys::jstring,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{Mutex, OnceLock},
};

static SESSION: OnceLock<Mutex<Bridge>> = OnceLock::new();

fn call(
    mut env: JNIEnv<'_>,
    first: JString<'_>,
    second: Option<JString<'_>>,
    action: impl FnOnce(&mut Bridge, &str, &str) -> String,
) -> jstring {
    let response = catch_unwind(AssertUnwindSafe(|| {
        let Ok(input) = env.get_string(&first) else {
            return error("分流参数无效");
        };
        let a = String::from(input);
        let b = match second {
            Some(raw) => match env.get_string(&raw) {
                Ok(s) => String::from(s),
                Err(_) => return error("分流参数无效"),
            },
            None => String::new(),
        };
        let Ok(mut session) = SESSION.get_or_init(Mutex::default).lock() else {
            return error("分流会话不可用");
        };
        action(&mut session, &a, &b)
    }))
    .unwrap_or_else(|_| error("分流异常"));
    env.new_string(response)
        .map_or(ptr::null_mut(), |s| s.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_roxi_app_Adaptive_begin(
    env: JNIEnv<'_>,
    _this: JObject<'_>,
    scope: JString<'_>,
    remembered: JString<'_>,
) -> jstring {
    call(env, scope, Some(remembered), Bridge::begin)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_roxi_app_Adaptive_tick(
    env: JNIEnv<'_>,
    _this: JObject<'_>,
    observations: JString<'_>,
    result: JString<'_>,
) -> jstring {
    call(env, observations, Some(result), Bridge::tick)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_roxi_app_Adaptive_close(
    env: JNIEnv<'_>,
    _this: JObject<'_>,
    rejected: JString<'_>,
) -> jstring {
    call(env, rejected, None, |bridge, s, _| bridge.close(s))
}
