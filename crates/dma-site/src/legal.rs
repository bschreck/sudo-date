// Implements 13:7:1i — `/terms` and `/privacy`: the server's `/terms.txt` and `/privacy.txt`, from the same text,
// in the site's look.
use dma_proto::legal::{LegalBlock, PRIVACY_TXT, TERMS_TXT, legal_page};
use leptos::prelude::*;

fn page(text: &'static str, txt_path: &'static str) -> impl IntoView {
    let p = legal_page(text);
    view! {
        <article class="wrap narrow card legal">
            <h1>{p.title}</h1>
            {p.note.map(|n| view! { <p class="legal-note muted">{n}</p> })}
            {p.blocks.into_iter().map(|b| match b {
                LegalBlock::Numbered(items) => view! {
                    <ol>{items.into_iter().map(|i| view! { <li>{i}</li> }).collect_view()}</ol>
                }.into_any(),
                LegalBlock::Section { heading, text } => view! {
                    <section><h2>{heading}</h2><p>{text}</p></section>
                }.into_any(),
                LegalBlock::Paragraph(text) => view! { <p>{text}</p> }.into_any(),
            }).collect_view()}
            <p class="small muted legal-raw">"For agents, the same text is at "<a href=txt_path rel="external">{txt_path}</a>"."</p>
        </article>
    }
}

#[component]
pub fn Terms() -> impl IntoView {
    page(TERMS_TXT, "/terms.txt")
}

#[component]
pub fn Privacy() -> impl IntoView {
    page(PRIVACY_TXT, "/privacy.txt")
}
