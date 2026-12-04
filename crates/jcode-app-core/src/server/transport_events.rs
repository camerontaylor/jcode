use super::*;

pub(super) fn event_for_transport(
    mut event: ServerEvent,
    supports_turn_identity: bool,
) -> Option<ServerEvent> {
    if supports_turn_identity {
        return Some(event);
    }
    loop {
        event = match event {
            ServerEvent::TurnEvent { event, .. } => *event,
            // Identity-only bookkeeping is omitted for legacy readers.
            ServerEvent::TurnStarted { .. } | ServerEvent::TurnState { .. } => return None,
            event => return Some(event),
        };
    }
}
