+++
category = "Changed"
title = "Each read returns a `RecordedEvent` in place of an `Event`, also in the `Store` and `Reader` traits and in evan-postgres, so use `RecordedEvent::event` or `into_event` to get the event that the application appended"
+++
