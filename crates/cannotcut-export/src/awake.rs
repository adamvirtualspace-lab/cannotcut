//! Keeping the computer from going to sleep by itself while a film is made. The screen may
//! still turn off, and closing a laptop's lid still does what Windows is set to do.

/// While this is held, the computer does not go to sleep for want of anyone using it. It
/// counts for the thread it was made on, and must be dropped there.
pub struct Awake(std::marker::PhantomData<*const ()>);

impl Awake {
    pub fn keep() -> Self {
        #[cfg(windows)]
        set(CONTINUOUS | SYSTEM_REQUIRED);
        Self(std::marker::PhantomData)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        #[cfg(windows)]
        set(CONTINUOUS);
    }
}

/// What is asked for stays so until it is changed.
#[cfg(windows)]
const CONTINUOUS: u32 = 0x8000_0000;
#[cfg(windows)]
const SYSTEM_REQUIRED: u32 = 0x0000_0001;

/// Tells Windows what this thread needs, and gives what it needed before; 0 if it would not.
#[cfg(windows)]
fn set(state: u32) -> u32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(state: u32) -> u32;
    }
    unsafe { SetThreadExecutionState(state) }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_computer_is_kept_awake_only_while_it_is_held() {
        let awake = Awake::keep();
        assert_eq!(set(CONTINUOUS | SYSTEM_REQUIRED), CONTINUOUS | SYSTEM_REQUIRED);
        drop(awake);
        assert_eq!(set(CONTINUOUS), CONTINUOUS);
    }
}
