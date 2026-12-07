// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The test-only pause of DF-15 P2: a unit test can make the catalog change between a read's lookup and its store read.  In every
//! build but this crate's own unit tests, `pause` is an empty function.

#[cfg(test)]
thread_local! {
    static HOOK: std::cell::RefCell<Option<Box<dyn FnMut()>>> = const { std::cell::RefCell::new(None) };
}

/// Called after a file's lookup and the grants' check, immediately before the store read.
#[inline(always)]
pub(crate) fn pause() {
    #[cfg(test)]
    HOOK.with(|h| {
        if let Some(f) = h.borrow_mut().as_mut() {
            f();
        }
    });
}

/// (Unit tests) What `pause` does on this thread.
#[cfg(test)]
pub(crate) fn set(f: Option<Box<dyn FnMut()>>) {
    HOOK.with(|h| *h.borrow_mut() = f);
}
