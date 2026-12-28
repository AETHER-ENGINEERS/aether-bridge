package dev.aetherengineers.companion;

/** Added to {@code net.minecraft.network.Connection} by ConnectionMixin. */
public interface BridgeConnection {
    BridgeIdentity aether$identity();

    void aether$setIdentity(BridgeIdentity identity);
}
