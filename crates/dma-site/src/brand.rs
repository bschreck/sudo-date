// Implements 13:7:5, 13:7:5c — the sudo.date mark, wordmark and `$ sudo date▌` prompt as components.
use leptos::prelude::*;

/// The coffee-mug mark whose steam is a `#` (same drawing as `assets/mark.svg`).
#[component]
pub fn Mark(#[prop(default = 34)] size: u32) -> impl IntoView {
    view! {
        <svg class="mark" width=size height=size viewBox="0 0 64 64" aria-hidden="true">
            <circle cx="32" cy="32" r="29" style="fill:var(--sd-mark);stroke:var(--sd-line)" stroke-width="3"/>
            <path d="M25 10v12M33 10v12M21 14h16M21 19h16" style="stroke:var(--sd-line)" stroke-width="2.6" stroke-linecap="round"/>
            <path d="M17 27h25v12a10 10 0 0 1-10 10h-5a10 10 0 0 1-10-10z" style="fill:var(--sd-bg);stroke:var(--sd-line)" stroke-width="3" stroke-linejoin="round"/>
            <path d="M42 30h3a5 5 0 0 1 0 10h-3" style="fill:none;stroke:var(--sd-line)" stroke-width="3"/>
            <path d="M29.5 44C24 40.5 23 37 25.3 35.2c1.9-1.4 3.7-.4 4.2 1.4.5-1.8 2.3-2.8 4.2-1.4 2.3 1.8 1.3 5.3-4.2 8.8z" style="fill:var(--sd-action)"/>
        </svg>
    }
}

/// A small heart, used as the wordmark's dot and as the prompt's cursor.
#[component]
pub fn Heart(#[prop(default = "heart")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=class viewBox="0 0 16 14" aria-hidden="true">
            <path d="M8 14C1 9.6-.6 5.2 1.8 2.6 3.9.4 6.6 1.1 8 3.3 9.4 1.1 12.1.4 14.2 2.6 16.6 5.2 15 9.6 8 14z"/>
        </svg>
    }
}

/// Lowercase `sudo·date` with a heart for the dot; reads as "sudo.date" to screen readers.
#[component]
pub fn Wordmark() -> impl IntoView {
    view! {
        <span class="wordmark" aria-label="sudo.date" role="img">"sudo"<Heart/>"date"</span>
    }
}

/// The terminal touch (13:7:5): `$ sudo date` with a heart cursor, in the mono face.
#[component]
pub fn ShellPrompt(#[prop(default = "")] args: &'static str) -> impl IntoView {
    view! {
        <p class="shell"><span class="prompt-sign">"$"</span>" sudo date"{args}<Heart class="cursor"/></p>
    }
}
