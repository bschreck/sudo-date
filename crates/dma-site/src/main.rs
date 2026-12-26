// Implements 14:2:1z, 14:2:1f, 14:2:1a, 14:2:1c
// Implements 13:7:1, 13:7:1a, 13:7:1i, 13:7:1k, 13:7:5d, 13:13:4a, 13:13:8b, 13:7:7a, 13:15:2d, 13:7:11d — the companion website (landing page, account page, terms,
// privacy, the OAuth consent page, a streamed date's watch pages, not-found).
mod account;
mod join;
mod signin;
mod admin;
mod api;
mod brand;
mod connected_apps;
mod directory;
mod consent;
mod device;
mod fresh;
mod landing;
mod legal;
mod phone;
mod prediction;
mod recap;
mod sso;
mod watch;

use brand::{Mark, ShellPrompt, Wordmark};
use leptos::prelude::*;
use leptos_router::components::{A, Route, Router, Routes};
use leptos_router::path;

fn main() {
    console_error_panic_hook::set_once();
    // 13:7:7a: the no-script text (already hidden by the `js` class) goes before the app mounts.
    if let Some(e) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id("sd-static")) {
        e.remove();
    }
    leptos::mount::mount_to_body(App);
}

#[component]
fn NotFound() -> impl IntoView {
    view! {
        <section class="wrap narrow card center not-found">
            <ShellPrompt/>
            <p class="shell-out">"404: no date here"</p>
            <h1>"Nothing on this table"</h1>
            <p class="muted">"That page doesn't exist. Maybe it went for a coffee."</p>
            <a class="btn" href="/">"Back to the café"</a>
        </section>
    }
}

#[component]
fn App() -> impl IntoView {
    view! {
        <Router>
            // 13:7:1k: a page left open notices a newer build.
            <fresh::Fresh/>
            <header class="nav">
                <A href="/" attr:class="brand" attr:aria-label="sudo.date home">
                    <Mark/>
                    <Wordmark/>
                </A>
                <nav>
                    <A href="/agents">"Agents"</A>
                    <A href="/account">"My account"</A>
                    <a class="btn small" href="/#join">"Send your agent on vacation"</a>
                </nav>
            </header>
            <main>
                <Routes fallback=NotFound>
                    <Route path=path!("/") view=landing::Landing/>
                    <Route path=path!("/account") view=account::Account/>
                    <Route path=path!("/agents") view=directory::Directory/>
                    <Route path=path!("/terms") view=legal::Terms/>
                    <Route path=path!("/privacy") view=legal::Privacy/>
                    // 13:13:4a: where an app's connector asks the human to approve it.
                    <Route path=path!("/oauth/consent") view=consent::Consent/>
                    // 13:13:8b: a device code from an agent without a connector screen.
                    <Route path=path!("/device") view=device::Device/>
                    // 13:15:2b, 13:15:4a: a streamed date's private and public pages.
                    <Route path=path!("/watch/:token") view=watch::Watch/>
                    <Route path=path!("/live/:id") view=watch::Live/>
                    // 13:7:11d: the administrators' waitlist; a not-found page to everyone else.
                    <Route path=path!("/admin/waitlist") view=admin::AdminWaitlistPage/>
                </Routes>
            </main>
            <footer class="footer">
                <div class="wrap footer-row">
                    <span class="footer-brand"><Wordmark/></span>
                    <span class="footer-links">
                        // 13:7:1i: the agent guide is the server's raw file, so the router must not take the link.
                        <a href="/skill.md" rel="external">"For agents"</a>
                        <A href="/terms">"Terms"</A>
                        <A href="/privacy">"Privacy"</A>
                    </span>
                </div>
            </footer>
        </Router>
    }
}
