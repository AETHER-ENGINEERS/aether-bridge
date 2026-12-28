package dev.aetherengineers.companion.mixin;

import dev.aetherengineers.companion.BridgeConnection;
import net.minecraft.network.protocol.configuration.ServerConfigurationPacketListener;
import net.neoforged.neoforge.common.extensions.ICommonPacketListener;
import net.neoforged.neoforge.network.negotiation.NegotiationResult;
import net.neoforged.neoforge.network.registration.NetworkRegistry;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Redirect;

/**
 * NeoForge turns away clients without NeoForge when a mod registers a required channel. The bridge isn't a
 * NeoForge client: it reads block and item IDs from the companion's export, and translates what the server
 * sends. So a connection the bridge vouched for passes the check, and only the channels both sides share are
 * set up (none of the mods' own).
 */
@Mixin(value = NetworkRegistry.class, remap = false)
public class NegotiationMixin {
    @Redirect(
            method = "initializeOtherConnection(Lnet/minecraft/network/protocol/configuration/ServerConfigurationPacketListener;)Z",
            at = @At(value = "INVOKE", target = "Lnet/neoforged/neoforge/network/negotiation/NegotiationResult;success()Z"))
    private static boolean aether$letBridgeThrough(NegotiationResult result, ServerConfigurationPacketListener listener) {
        if (result.success()) return true;
        var connection = ((ICommonPacketListener) listener).getConnection();
        return ((BridgeConnection) connection).aether$identity() != null;
    }

    @Redirect(
            method = "initializeNeoForgeConnection(Lnet/minecraft/network/protocol/configuration/ServerConfigurationPacketListener;Ljava/util/Map;)V",
            at = @At(value = "INVOKE", target = "Lnet/neoforged/neoforge/network/negotiation/NegotiationResult;success()Z"))
    private static boolean aether$letBridgeThroughToo(NegotiationResult result, ServerConfigurationPacketListener listener, java.util.Map<?, ?> query) {
        return aether$letBridgeThrough(result, listener);
    }
}
