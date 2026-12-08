mod email_sender;

pub mod smtp;

pub use self::email_sender::{Email, EmailContent, EmailSender};
