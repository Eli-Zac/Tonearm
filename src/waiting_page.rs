//! Settings' Unsent plays page: the plays not yet told to Last.fm or
//! YouTube Music (`tonearm_core::outbox`), and its Send now.

use crate::{on_ui, App, ToastIcon, WaitingPlay, WaitingView};
use slint::{ModelRc, VecModel};
use std::rc::Rc;
use tonearm_core::outbox::{self, Waiting};

/// The most plays listed for each service; the rest are counted.
const SHOWN: usize = 100;

fn waiting() -> Vec<Waiting> {
    outbox::waiting(crate::canvas::unix_now())
}

impl App {
    pub(crate) fn waiting_show(&self) {
        let all = waiting();
        let of = |lastfm: bool| all.iter().filter(move |w| w.lastfm == lastfm);
        let rows = |lastfm: bool| {
            let rows = of(lastfm).take(SHOWN).map(|w| WaitingPlay { title: w.title.as_str().into(), line: w.line().into() });
            ModelRc::new(VecModel::from(rows.collect::<Vec<_>>()))
        };
        let more = |lastfm: bool| of(lastfm).count().saturating_sub(SHOWN) as i32;
        self.ui.set_waiting(WaitingView {
            line: outbox::waiting_line(&all).into(),
            can_send: !all.is_empty(),
            lastfm: rows(true),
            lastfm_more: more(true),
            youtube: rows(false),
            youtube_more: more(false),
        });
    }

    pub(crate) fn waiting_send(self: &Rc<Self>) {
        let Some(doing) = self.begin("waiting-send") else { return };
        let (services, client) = (self.services.clone(), self.client.clone());
        self.api.run(move || {
            services.send_waiting(&client);
            on_ui(move |app| {
                drop(doing);
                app.waiting_show();
                if waiting().is_empty() {
                    app.toast_icon(ToastIcon::Done, "Sent");
                } else {
                    app.toast_problem("Some couldn't be sent yet");
                }
            });
        });
    }
}
