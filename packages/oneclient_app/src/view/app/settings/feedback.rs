use freya::prelude::*;
use oneclient_core::feedback::{
    self, MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS, ReportDraft, ReportKind,
};

use super::settings_page;
use crate::Route;
use crate::components::{Button, IconType, TextInput, toggle};
use crate::hooks::use_dispatch;
use crate::i18n::{t, tf};
use crate::layout::SearchItem;
use crate::theme::{colors, text_size};
use crate::view::app::settings::section_header;

#[derive(PartialEq)]
pub struct SettingsFeedback;

#[derive(PartialEq, Clone)]
enum Status {
    Idle,
    Sending,
    Filed { duplicate: bool, issue_url: String },
    Failed(String),
}

impl Component for SettingsFeedback {
    fn render(&self) -> impl IntoElement {
        let mut kind = use_state(|| ReportKind::Bug);
        let mut title = use_state(String::new);
        let mut description = use_state(String::new);
        let attach_log = use_state(|| true);
        let mut status = use_state(|| Status::Idle);
        let dispatch = use_dispatch();
        let configured = feedback::endpoint().is_some();

        let busy = *status.read() == Status::Sending;
        let title_count = title.read().chars().count();
        let description_count = description.read().chars().count();
        let title_over = title_count > MAX_TITLE_CHARS;
        let description_over = description_count > MAX_DESCRIPTION_CHARS;
        let can_send = configured
            && !busy
            && !title_over
            && !description_over
            && !title.read().trim().is_empty()
            && !description.read().trim().is_empty();

        // Explain why the report cannot be sent yet instead of only disabling
        // the button: incomplete input, or input past the limits the service
        // accepts.
        let validation_hint: Option<String> = if !configured || busy {
            None
        } else if title_over {
            Some(tf(
                "oneclient.settings.feedback.validation.title_too_long",
                &[&title_count],
            ))
        } else if description_over {
            Some(tf(
                "oneclient.settings.feedback.validation.description_too_long",
                &[&description_count],
            ))
        } else if title.read().trim().is_empty() || description.read().trim().is_empty() {
            Some(t("oneclient.settings.feedback.validation.incomplete").to_string())
        } else {
            None
        };
        let input_invalid = title_over || description_over;

        let send = {
            move |_| {
                let draft = ReportDraft {
                    kind: *kind.read(),
                    title: title.read().trim().to_string(),
                    description: description.read().trim().to_string(),
                    diagnostics: attach_log.read().then(feedback::log_tail).flatten(),
                };
                status.set(Status::Sending);
                let dispatch = dispatch.clone();
                spawn_in_window(async move {
                    match feedback::submit(&draft, env!("CARGO_PKG_VERSION")).await {
                        Ok(submitted) => {
                            let duplicate = submitted.already_reported;
                            let issue_url = submitted.issue_url.clone();
                            status.set(Status::Filed {
                                duplicate,
                                issue_url: issue_url.clone(),
                            });
                            title.set(String::new());
                            description.set(String::new());
                            dispatch
                                .notify(t("oneclient.settings.feedback.success.title"))
                                .body(tf(
                                    "oneclient.settings.feedback.success.body",
                                    &[&submitted.issue_number.to_string()],
                                ))
                                .toast_only()
                                .send();
                        }
                        Err(err) => {
                            status.set(Status::Failed(err.to_string()));
                            dispatch
                                .notify(t("oneclient.settings.feedback.failure.title"))
                                .body(err.to_string())
                                .error()
                                .toast_only()
                                .send();
                        }
                    }
                });
            }
        };

        settings_page()
            .child(
                rect()
                    .vertical()
                    .width(Size::fill())
                    .spacing(4.)
                    .child(
                        label()
                            .text(t("oneclient.settings.feedback.header"))
                            .font_size(text_size(16.))
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(colors::fg_primary()),
                    )
                    .child(
                        label()
                            .text(t("oneclient.settings.feedback.subheader"))
                            .font_size(text_size(12.))
                            .color(colors::fg_primary()),
                    ),
            )
            .child(section_header(t("oneclient.settings.feedback.section")))
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .spacing(8.)
                    .child(if *kind.read() == ReportKind::Bug {
                        Button::new()
                            .primary()
                            .on_press(move |_| kind.set(ReportKind::Bug))
                            .text(t("oneclient.settings.feedback.kind.bug"))
                    } else {
                        Button::new()
                            .on_press(move |_| kind.set(ReportKind::Bug))
                            .text(t("oneclient.settings.feedback.kind.bug"))
                    })
                    .child(if *kind.read() == ReportKind::Feedback {
                        Button::new()
                            .primary()
                            .on_press(move |_| kind.set(ReportKind::Feedback))
                            .text(t("oneclient.settings.feedback.kind.feedback"))
                    } else {
                        Button::new()
                            .on_press(move |_| kind.set(ReportKind::Feedback))
                            .text(t("oneclient.settings.feedback.kind.feedback"))
                    }),
            )
            .child(
                rect()
                    .vertical()
                    .width(Size::fill())
                    .child(
                        TextInput::new(title)
                            .placeholder(t("oneclient.settings.feedback.title.placeholder"))
                            .width(Size::fill()),
                    )
                    .child(char_counter(title_count, MAX_TITLE_CHARS, title_over)),
            )
            .child(
                rect()
                    .vertical()
                    .width(Size::fill())
                    .child(
                        TextInput::new(description)
                            .multiline(true)
                            .auto_grow(140.)
                            .placeholder(t("oneclient.settings.feedback.description.placeholder"))
                            .width(Size::fill()),
                    )
                    .child(char_counter(
                        description_count,
                        MAX_DESCRIPTION_CHARS,
                        description_over,
                    )),
            )
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .spacing(8.)
                    .cross_align(Alignment::Center)
                    .child(toggle(attach_log))
                    .child(
                        label()
                            .text(t("oneclient.settings.feedback.attach"))
                            .font_size(text_size(12.))
                            .color(colors::fg_primary()),
                    ),
            )
            .child(validation_area(validation_hint, input_invalid))
            .child(status_area(&status, configured))
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .main_align(Alignment::End)
                    .spacing(8.)
                    .child(
                        Button::new()
                            .primary()
                            .disabled(!can_send)
                            .on_press(send)
                            .text(if busy {
                                t("oneclient.settings.feedback.sending")
                            } else {
                                t("oneclient.settings.feedback.send")
                            }),
                    ),
            )
            .into_element()
    }
}

fn char_counter(count: usize, max: usize, over: bool) -> impl IntoElement {
    if count == 0 {
        return rect()
            .width(Size::fill())
            .height(Size::px(0.))
            .into_element();
    }

    rect()
        .horizontal()
        .width(Size::fill())
        .main_align(Alignment::End)
        .child(
            label()
                .text(tf("oneclient.settings.feedback.count", &[&count, &max]))
                .font_size(text_size(12.))
                .color(if over {
                    colors::danger()
                } else {
                    colors::fg_secondary()
                }),
        )
        .into_element()
}

fn validation_area(hint: Option<String>, invalid: bool) -> impl IntoElement {
    let Some(text) = hint else {
        return rect()
            .width(Size::fill())
            .height(Size::px(0.))
            .into_element();
    };

    rect()
        .horizontal()
        .width(Size::fill())
        .child(
            label()
                .text(text)
                .font_size(text_size(12.))
                .color(if invalid {
                    colors::danger()
                } else {
                    colors::fg_secondary()
                }),
        )
        .into_element()
}

fn status_area(status: &State<Status>, configured: bool) -> impl IntoElement {
    let text: Option<String> = match &*status.read() {
        Status::Idle if !configured => Some(t("oneclient.settings.feedback.disabled").to_string()),
        Status::Idle | Status::Sending => None,
        Status::Filed {
            duplicate,
            issue_url,
        } => Some(if *duplicate {
            tf("oneclient.settings.feedback.duplicate", &[issue_url])
        } else {
            tf("oneclient.settings.feedback.filed", &[issue_url])
        }),
        Status::Failed(message) => Some(tf(
            "oneclient.settings.feedback.error",
            &[&format_error(message)],
        )),
    };

    let Some(text) = text else {
        return rect().width(Size::fill()).height(Size::px(0.));
    };

    rect().horizontal().width(Size::fill()).child(
        label()
            .text(text)
            .font_size(text_size(12.))
            .color(colors::fg_primary()),
    )
}

fn format_error(message: &str) -> String {
    message.lines().next().unwrap_or(message).to_string()
}

inventory::submit! {
    SearchItem {
        id: "feedback.report",
        icon: IconType::MessageTextSquare01,
        title: "oneclient.settings.feedback.header",
        description: "oneclient.layout.search.feedback.description",
        keywords: &["feedback", "bug", "crash", "report", "issue", "github"],
        route: Route::SettingsFeedback {},
    }
}
