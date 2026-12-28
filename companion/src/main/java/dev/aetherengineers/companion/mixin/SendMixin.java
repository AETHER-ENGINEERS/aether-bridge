package dev.aetherengineers.companion.mixin;

import dev.aetherengineers.companion.BridgeConnection;
import net.minecraft.network.Connection;
import net.minecraft.network.PacketSendListener;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.common.ClientboundCustomPayloadPacket;
import net.minecraft.server.network.ServerCommonPacketListenerImpl;
import net.neoforged.neoforge.common.extensions.ICommonPacketListener;
import net.neoforged.neoforge.network.registration.NetworkRegistry;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.ModifyVariable;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * Mods send their own payloads (configuration tasks, then play) to every player. A bridge player has none of
 * the mods' channels, and NeoForge would throw; the bridge couldn't read them anyway. So for bridge players,
 * mod payloads on channels they don't have are dropped here. Everything vanilla goes through.
 */
@Mixin(ServerCommonPacketListenerImpl.class)
public abstract class SendMixin {
    @Shadow @Final protected Connection connection;

    /** Item stacks go to bridge players in the form the bridge reads (see BridgeItems). */
    @ModifyVariable(method = "send(Lnet/minecraft/network/protocol/Packet;Lnet/minecraft/network/PacketSendListener;)V", at = @At("HEAD"), argsOnly = true)
    private Packet<?> aether$simplifyItems(Packet<?> packet) {
        if (((BridgeConnection) connection).aether$identity() == null) return packet;
        return dev.aetherengineers.companion.BridgeItems.rewrite(packet);
    }

    @Inject(method = "send(Lnet/minecraft/network/protocol/Packet;Lnet/minecraft/network/PacketSendListener;)V", at = @At("HEAD"), cancellable = true)
    private void aether$dropModPayloads(Packet<?> packet, PacketSendListener listener, CallbackInfo ci) {
        if (!(packet instanceof ClientboundCustomPayloadPacket custom)) return;
        if (((BridgeConnection) connection).aether$identity() == null) return;
        var payload = custom.payload();
        if (NetworkRegistry.isModdedPayload(payload)
                && !NetworkRegistry.hasChannel((ICommonPacketListener) (Object) this, payload.type().id())) {
            ci.cancel();
        }
    }
}
