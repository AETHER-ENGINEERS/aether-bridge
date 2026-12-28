package dev.aetherengineers.companion.mixin;

import dev.aetherengineers.companion.BridgeConnection;
import dev.aetherengineers.companion.BridgeIdentity;
import net.minecraft.network.Connection;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;

@Mixin(Connection.class)
public class ConnectionMixin implements BridgeConnection {
    @Unique
    private BridgeIdentity aether$identity;

    @Override
    public BridgeIdentity aether$identity() {
        return aether$identity;
    }

    @Override
    public void aether$setIdentity(BridgeIdentity identity) {
        this.aether$identity = identity;
    }
}
