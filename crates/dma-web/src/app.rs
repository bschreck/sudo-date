// Implements 1:2:1a, 8:1:1a, 8:2:2a, 13:7:5e

use crate::pages::{
    archive::ArchivePage, dashboard::DashboardPage, live_date::LiveDatePage, lounge::LoungePage,
    onboarding::OnboardingPage,
};
use leptos::prelude::*;
use leptos_router::components::{A, Route, Router, Routes};
use leptos_router::path;

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <div class="app-shell">
                <header class="top-nav">
                    <A href="/" attr:class="brand">
                        <span class="brand-orb" />
                        <span class="brand-title">"sudo.date"</span>
                    </A>
                    <nav class="nav-links">
                        <A href="/" attr:class="nav-link">"Home"</A>
                        <A href="/onboarding" attr:class="nav-link">"Set Up"</A>
                        <A href="/lounge" attr:class="nav-link">"Live Lounge"</A>
                    </nav>
                </header>
                <main>
                    <Routes fallback=|| view! {
                        <section class="page-container">
                            <div class="card">
                                <h2 class="card-title">"Wrong table!"</h2>
                                <p class="muted">"Looks like this corner of the café doesn't exist. Head back home or peek in on a live date."</p>
                                <A href="/" attr:class="btn btn-primary">"Back Home"</A>
                            </div>
                        </section>
                    }>
                        <Route path=path!("/") view=DashboardPage/>
                        <Route path=path!("/onboarding") view=OnboardingPage/>
                        <Route path=path!("/dates/:id/live") view=LiveDatePage/>
                        <Route path=path!("/lounge") view=LoungePage/>
                        <Route path=path!("/dates/:id/archive") view=ArchivePage/>
                    </Routes>
                </main>
            </div>
        </Router>
    }
}
