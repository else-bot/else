use super::*;

pub(super) async fn send(
    config: &MailConfig,
    auth: &Auth,
    draft: &Draft,
    reply: Option<ThreadHeaders>,
    phase: &mut SendPhase,
) -> Result<Value, MailError> {
    let message = compose(&config.address, draft, reply)?;
    send_prepared(config, auth, draft, message, phase, &tls_connector()?).await
}

pub(super) async fn send_prepared(
    config: &MailConfig,
    auth: &Auth,
    draft: &Draft,
    message: Vec<u8>,
    phase: &mut SendPhase,
    connector: &TlsConnector,
) -> Result<Value, MailError> {
    let from = SmtpReversePath::SmtpMailbox(smtp_address(&config.address)?);
    let recipients = draft
        .to
        .iter()
        .chain(&draft.cc)
        .chain(&draft.bcc)
        .map(|a| smtp_address(a).map(SmtpForwardPath))
        .collect::<Result<Vec<_>, _>>()?;
    let recipient_count = recipients.len();
    *phase = SendPhase::Connect;
    let mut client = Smtp::open_with(&config.smtp, auth, connector).await?;
    client
        .transmit(from, recipients, message.clone(), phase)
        .await
        .map_err(smtp_failure)?;
    let _ = client.quit().await;
    drop(client);
    tracing::debug!(
        bytes = message.len(),
        attachments = draft.attachments.len(),
        recipients = recipient_count,
        "SMTP server accepted outgoing message"
    );
    let sent_copy_saved = if matches!(config.provider, Provider::Gmail | Provider::Microsoft) {
        None
    } else {
        let saved = save_sent_copy(config, auth, &message, connector).await;
        if let Err(error) = &saved {
            tracing::warn!(
                code = error.code.as_str(),
                reason = %error.reason(),
                "saving Sent copy after SMTP acceptance failed"
            );
        }
        Some(saved.is_ok())
    };
    Ok(json!({"sent":true, "sent_copy_saved":sent_copy_saved}))
}

/// Appends the accepted message to the Sent folder, marked read.
async fn save_sent_copy(
    config: &MailConfig,
    auth: &Auth,
    message: &[u8],
    connector: &TlsConnector,
) -> Result<(), MailError> {
    let mut imap = Imap::open_with(&config.imap, auth, connector).await?;
    imap.append(
        mailbox(&config.sent_folder)?,
        message,
        ImapMessageAppendOptions {
            flags: vec![Flag::Seen],
            ..Default::default()
        },
    )
    .await
    .map_err(failure)?;
    let _ = imap.logout().await;
    Ok(())
}

/// An SMTP failure. A refusal keeps only the server's reply code: its
/// text can quote the message.
pub(super) fn smtp_failure(error: SmtpClientError) -> MailError {
    use io_smtp::rfc5321::{mail::SmtpMailError, rcpt::SmtpRcptError};
    let refused = |what: &str, code: u16| {
        MailError::new(MailErrorCode::MailRejected)
            .cause(format!("the mail server refused {what} with code {code}"))
    };
    match error {
        SmtpClientError::Io(error) => io_failure(error),
        SmtpClientError::Mail(SmtpMailError::Rejected { code, .. }) => refused("the sender", code),
        SmtpClientError::Rcpt(SmtpRcptError::Rejected { code, .. }) => refused("a recipient", code),
        SmtpClientError::Data(SmtpDataError::CommandRejected { code, .. }) => {
            refused("to take the message", code)
        }
        SmtpClientError::Data(SmtpDataError::BodyRejected { code, .. }) => {
            refused("the message", code)
        }
        _ => MailError::new(MailErrorCode::MailTransportFailed)
            .cause("the mail server's reply was not understood"),
    }
}
