//! Retries, drops, and settles outbox deliveries.

use super::*;

impl Store {
    #[cfg(test)]
    pub fn retry(&mut self, id: &str) -> std::io::Result<()> {
        if let Some(index) = self.outbox.iter().position(|delivery| delivery.id == id) {
            self.change(|store| {
                store.outbox[index].attempts = store.outbox[index].attempts.saturating_add(1);
                store.outbox[index].status = DeliveryStatus::Pending;
                store.outbox[index].updated = now();
            })?;
        }

        Ok(())
    }

    pub fn sending(&mut self, id: &str) -> std::io::Result<()> {
        self.update_delivery(id, |delivery| {
            delivery.status = DeliveryStatus::Sending;
            delivery.last_error = None;
            delivery.updated = now();
        })
    }

    pub fn forget_delivery(&mut self, id: &str) -> std::io::Result<()> {
        if !self.outbox.iter().any(|delivery| delivery.id == id) {
            return Ok(());
        }

        self.change(|store| store.outbox.retain(|delivery| delivery.id != id))
    }

    pub fn uncertain(&mut self, id: &str, error: impl Into<String>) -> std::io::Result<()> {
        let error = error.into();

        self.update_delivery(id, |delivery| {
            delivery.status = DeliveryStatus::Uncertain;
            delivery.last_error = Some(error);
            delivery.updated = now();
        })
    }

    pub fn retry_delivery(&mut self, id: &str) -> std::io::Result<()> {
        let Some(delivery) = self.outbox.iter().find(|delivery| delivery.id == id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Delivery was not found.",
            ));
        };

        if delivery.status != DeliveryStatus::Uncertain {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Only uncertain deliveries can be retried.",
            ));
        }

        self.update_delivery(id, |delivery| {
            delivery.status = DeliveryStatus::Pending;
            delivery.last_error = None;
            delivery.updated = now();
        })
    }

    pub fn drop_delivery(&mut self, id: &str) -> std::io::Result<()> {
        if !self.outbox.iter().any(|delivery| delivery.id == id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Delivery was not found.",
            ));
        }

        self.dead(id)
    }

    pub fn drop_deliveries(&mut self, channel: Option<&str>) -> std::io::Result<usize> {
        let count = self
            .outbox
            .iter()
            .filter(|item| channel.is_none_or(|channel| item.channel == channel))
            .count();

        if count == 0 {
            return Ok(0);
        }

        self.change(|store| {
            let deliveries = std::mem::take(&mut store.outbox);

            for delivery in deliveries {
                if channel.is_none_or(|channel| delivery.channel == channel) {
                    store.receipt(&delivery.id, Receipt::Stopped);
                    store.dead.push(delivery);
                } else {
                    store.outbox.push(delivery);
                }
            }

            if store.dead.len() > LIMIT {
                store.dead.drain(..store.dead.len() - LIMIT);
            }
        })?;

        Ok(count)
    }

    pub fn dead(&mut self, id: &str) -> std::io::Result<()> {
        if !self.outbox.iter().any(|delivery| delivery.id == id) {
            return Ok(());
        }

        self.change(|store| {
            if let Some(index) = store.outbox.iter().position(|item| item.id == id) {
                let delivery = store.outbox.remove(index);
                store.receipt(&delivery.id, Receipt::Stopped);
                store.dead.push(delivery);

                if store.dead.len() > LIMIT {
                    store.dead.drain(..store.dead.len() - LIMIT);
                }
            }
        })
    }

    #[cfg(test)]
    pub fn attempts(&self, id: &str) -> Option<u32> {
        self.outbox.iter().find(|delivery| delivery.id == id).map(|delivery| delivery.attempts)
    }
}
