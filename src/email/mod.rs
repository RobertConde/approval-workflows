mod templates;

use anyhow::{Context, Result};
use lettre::message::{header::ContentType, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde_json::Value;
use std::collections::HashMap;

use crate::config::Config;
use crate::workflow::types::{EmailAddressed, EmailRecipient, EmailTemplate};

pub async fn send(
    config: &Config,
    addressed: &EmailAddressed,
    template: &EmailTemplate,
    variables: &HashMap<String, Value>,
) -> Result<()> {
    let html = templates::render(template, variables)?;

    let mut builder = Message::builder().from(
        config
            .smtp
            .from
            .parse()
            .context("invalid smtp from address")?,
    );

    for recipient in &addressed.to {
        let addr = resolve_recipient(recipient, variables)?;
        builder = builder.to(addr.parse().with_context(|| format!("invalid to address: {addr}"))?);
    }

    for recipient in &addressed.cc {
        let addr = resolve_recipient(recipient, variables)?;
        builder = builder.cc(addr.parse().with_context(|| format!("invalid cc address: {addr}"))?);
    }

    let email = builder
        .multipart(MultiPart::alternative().singlepart(
            SinglePart::builder()
                .header(ContentType::TEXT_HTML)
                .body(html),
        ))
        .context("failed to build email message")?;

    let transport = if config.smtp.tls {
        let mut b = AsyncSmtpTransport::<Tokio1Executor>::relay(&config.smtp.host)
            .context("failed to build SMTP transport")?
            .port(config.smtp.port);
        if !config.smtp.username.is_empty() {
            b = b.credentials(Credentials::new(
                config.smtp.username.clone(),
                config.smtp.password.clone(),
            ));
        }
        b.build()
    } else {
        let mut b = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.smtp.host)
            .port(config.smtp.port);
        if !config.smtp.username.is_empty() {
            b = b.credentials(Credentials::new(
                config.smtp.username.clone(),
                config.smtp.password.clone(),
            ));
        }
        b.build()
    };

    transport.send(email).await.context("failed to send email")?;
    Ok(())
}

fn resolve_recipient(
    recipient: &EmailRecipient,
    variables: &HashMap<String, Value>,
) -> Result<String> {
    match recipient {
        EmailRecipient::Literal(addr) => Ok(addr.clone()),
        EmailRecipient::Variable { var } => {
            variables
                .get(var)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .with_context(|| format!("variable '{var}' not found or not a string"))
        }
    }
}
