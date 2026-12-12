//! Narration Enter ownership. Raw Input observes the same remote OK
//! separately and must not also dispatch a draft action at release.
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

struct Claim {
    context: String,
    owner: String,
    notify: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    pet: Option<Arc<Claim>>,
    main: Option<Arc<Claim>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    pet: None,
    main: None,
});
static ARMED: AtomicBool = AtomicBool::new(false);
static OFFER_CHANGED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

// The selected remote reports its Return twice, as a normal WebView key and
// as Raw Input. A delayed raw make can arrive after the reply has already ended.
static MAKE_STAMPS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
static NEXT_STAMP: AtomicUsize = AtomicUsize::new(0);

pub(super) fn note_make(stamp: u32) {
    let slot = NEXT_STAMP.fetch_add(1, Ordering::Relaxed) % MAKE_STAMPS.len();
    MAKE_STAMPS[slot].store(u64::from(stamp) + 1, Ordering::Release);
}

pub(super) fn owned_raw_make(stamp: u32) -> bool {
    MAKE_STAMPS.iter().any(|slot| {
        slot.compare_exchange(u64::from(stamp) + 1, 0, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    })
}

pub(crate) fn observe_offers(notify: impl Fn() + Send + Sync + 'static) {
    let _ = OFFER_CHANGED.set(Box::new(notify));
}

fn publish(state: std::sync::MutexGuard<'_, State>) {
    ARMED.store(
        state.pet.is_some() || state.main.is_some(),
        Ordering::Release,
    );
    drop(state);
    if let Some(notify) = OFFER_CHANGED.get() {
        notify();
    }
}

pub(crate) fn armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

// Recheck on the UI thread. Stopping the remote or unchecking interception
// while a background Enter is queued must revoke its permission to toggle.
pub(crate) fn can_control_narration() -> bool {
    super::native_input::exclusive_keys_active() || super::home_windows::chat_is_foreground()
}

pub(crate) fn offer() -> Option<(String, String)> {
    let state = STATE.lock().unwrap();
    let claim = state.pet.as_ref().or(state.main.as_ref())?;
    Some((claim.context.clone(), claim.owner.clone()))
}

pub(crate) fn matches(context: &str, owner: &str) -> bool {
    STATE
        .lock()
        .unwrap()
        .pet
        .as_ref()
        .is_some_and(|c| c.context == context && c.owner == owner)
}

pub(crate) fn main_matches(context: &str, owner: &str) -> bool {
    STATE
        .lock()
        .unwrap()
        .main
        .as_ref()
        .is_some_and(|c| c.context == context && c.owner == owner)
}

pub(crate) fn arm(
    main: bool,
    context: String,
    owner: String,
    notify: impl Fn() + Send + Sync + 'static,
) {
    let mut state = STATE.lock().unwrap();
    let slot = if main {
        &mut state.main
    } else {
        &mut state.pet
    };
    *slot = Some(Arc::new(Claim {
        context,
        owner,
        notify: Box::new(notify),
    }));
    publish(state);
}

pub(crate) fn dispatch(context: &str, owner: &str) -> bool {
    let state = STATE.lock().unwrap();
    let Some(claim) = state
        .pet
        .as_ref()
        .or(state.main.as_ref())
        .filter(|claim| claim.context == context && claim.owner == owner)
        .cloned()
    else {
        return false;
    };
    drop(state);
    (claim.notify)();
    true
}

pub(crate) fn clear_if(remove: impl FnOnce(&str, &str) -> bool) {
    let mut state = STATE.lock().unwrap();
    if state
        .pet
        .as_ref()
        .is_some_and(|c| remove(&c.context, &c.owner))
    {
        state.pet = None;
        publish(state);
    }
}

pub(crate) fn clear_main() {
    let mut state = STATE.lock().unwrap();
    if state.main.take().is_some() {
        publish(state);
    }
}
