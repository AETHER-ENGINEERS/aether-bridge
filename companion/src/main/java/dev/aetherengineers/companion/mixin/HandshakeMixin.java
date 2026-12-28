package dev.aetherengineers.companion.mixin;

import dev.aetherengineers.companion.AetherCompanion;
import dev.aetherengineers.companion.BridgeConnection;
import dev.aetherengineers.companion.BridgeIdentity;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.handshake.ClientIntentionPacket;
import net.minecraft.server.network.ServerHandshakePacketListenerImpl;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** Reads the bridge's token from the handshake and marks the connection. */
@Mixin(ServerHandshakePacketListenerImpl.class)
public class HandshakeMixin {
    @Shadow @Final private Connection connection;

    @Inject(method = "handleIntention", at = @At("HEAD"))
    private void aether$readToken(ClientIntentionPacket packet, CallbackInfo ci) {
        BridgeIdentity id = AetherCompanion.tokens().check(packet.hostName());
        if (id != null) ((BridgeConnection) connection).aether$setIdentity(id);
    }
}
