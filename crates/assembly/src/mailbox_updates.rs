//! Change signal over a mailbox, used by frontends to wake on new notifications.
use otto_core::mailbox::Mailbox;

pub struct Updates {
    receiver: tokio::sync::watch::Receiver<u64>,
    _subscription: otto_core::mailbox::MailboxSubscription,
}

impl Updates {
    pub async fn changed(&mut self) -> Result<(), tokio::sync::watch::error::RecvError> {
        self.receiver.changed().await
    }

    pub fn borrow(&self) -> tokio::sync::watch::Ref<'_, u64> {
        self.receiver.borrow()
    }

    pub fn borrow_and_update(&mut self) -> tokio::sync::watch::Ref<'_, u64> {
        self.receiver.borrow_and_update()
    }

    pub fn has_changed(&self) -> Result<bool, tokio::sync::watch::error::RecvError> {
        self.receiver.has_changed()
    }
}

pub fn updates(mailbox: &dyn Mailbox) -> Updates {
    let (sender, receiver) = tokio::sync::watch::channel(0_u64);
    let subscription = mailbox.on_change(Box::new(move || {
        sender.send_modify(|version| *version = version.wrapping_add(1))
    }));
    Updates {
        receiver,
        _subscription: subscription,
    }
}

#[cfg(test)]
mod tests;
