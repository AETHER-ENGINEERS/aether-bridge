package dev.aetherengineers.companion;

import java.util.UUID;

/** A Bedrock player the bridge vouched for: their Bedrock name and Xbox user ID. */
public record BridgeIdentity(String name, long xuid) {
    /** The Java UUID for this player: the XUID in the low bits, the same convention other bridges use. */
    public UUID uuid() {
        return new UUID(0L, xuid);
    }

    /** The name the player has on this server, with the configured prefix. */
    public String javaName(String prefix) {
        String n = (prefix + name.replace(' ', '_'));
        return n.length() > 16 ? n.substring(0, 16) : n;
    }
}
