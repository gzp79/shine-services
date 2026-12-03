use crate::{
    app_config::AuthConfig,
    app_state::AppState,
    integration::mailer::{Email, EmailContent, EmailSender},
    models::EmailSenderError,
};
use shine_infra::language::Language;
use tera::Tera;
use url::Url;

#[derive(Clone)]
pub struct AuthMailHandler<'a, E: EmailSender> {
    auth_config: &'a AuthConfig,
    mailer: &'a E,
    tera: &'a Tera,
}

impl<'a, E: EmailSender> AuthMailHandler<'a, E> {
    pub fn new(auth_config: &'a AuthConfig, mailer: &'a E, tera: &'a Tera) -> Self {
        Self { auth_config, mailer, tera }
    }

    fn find_subject(&self, html: &str) -> Option<String> {
        let start = html.find("<title>")? + "<title>".len();
        let end = html.find("</title>")?;
        let subject = &html[start..end];
        let subject = subject.trim();
        if subject.is_empty() {
            None
        } else {
            Some(subject.to_string())
        }
    }

    async fn send_email(
        &self,
        to: &str,
        link: Url,
        user_name: &str,
        lang: Option<Language>,
        template: &str,
    ) -> Result<(), EmailSenderError> {
        let mut context = tera::Context::new();

        context.insert("user", user_name);
        context.insert("link", link.as_str());
        context.insert("app", self.auth_config.app_name.as_str());

        let lang = lang.unwrap_or(Language::En);
        let html = self
            .tera
            .render(&format!("mail/{lang}/{template}"), &context)
            .expect("Failed to generate email html");

        self.mailer
            .send(
                "no-replay",
                to,
                Email {
                    subject: self.find_subject(&html).expect("Failed to extract subject"),
                    body: EmailContent::Html(html),
                },
            )
            .await?;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn send_email_confirmation(
        &self,
        to: &str,
        token: &str,
        user_name: &str,
        lang: Option<Language>,
    ) -> Result<(), EmailSenderError> {
        let mut redirect_url = self
            .auth_config
            .link_url
            .join("email-verify")
            .map_err(|err| EmailSenderError::SendFailed(err.to_string()))?;
        redirect_url.set_query(Some(&format!("token={token}&hint=email-confirm")));

        self.send_email(to, redirect_url, user_name, lang, "confirm.html").await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn send_email_change(
        &self,
        to: &str,
        token: &str,
        lang: Option<Language>,
        user_name: &str,
    ) -> Result<(), EmailSenderError> {
        let mut redirect_url = self
            .auth_config
            .link_url
            .join("email-verify")
            .map_err(|err| EmailSenderError::SendFailed(err.to_string()))?;
        redirect_url.set_query(Some(&format!("token={token}&hint=email-change")));

        self.send_email(to, redirect_url, user_name, lang, "change.html").await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn send_email_login(
        &self,
        to: &str,
        redirect_url: Url,
        user_name: &str,
        lang: Option<Language>,
    ) -> Result<(), EmailSenderError> {
        self.send_email(to, redirect_url, user_name, lang, "login.html").await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn send_email_register(
        &self,
        to: &str,
        redirect_url: Url,
        user_name: &str,
        lang: Option<Language>,
    ) -> Result<(), EmailSenderError> {
        self.send_email(to, redirect_url, user_name, lang, "register.html")
            .await
    }
}

impl AppState {
    pub fn auth_mail_handler(&self) -> AuthMailHandler<'_, impl EmailSender> {
        AuthMailHandler::new(self.auth_config(), self.email_sender(), self.tera())
    }
}
