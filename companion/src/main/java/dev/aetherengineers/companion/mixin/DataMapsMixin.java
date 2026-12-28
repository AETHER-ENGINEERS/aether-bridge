package dev.aetherengineers.companion.mixin;

import dev.aetherengineers.companion.Bridged;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.configuration.ServerConfigurationPacketListener;
import net.neoforged.neoforge.network.configuration.RegistryDataMapNegotiation;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Redirect;

/** Bridge players pass NeoForge's DataMaps check for NeoForge clients (see Bridged). */
@Mixin(value = RegistryDataMapNegotiation.class, remap = false)
public class DataMapsMixin {
    @Redirect(
            method = "run(Ljava/util/function/Consumer;)V",
            at = @At(value = "INVOKE", target = "Lnet/minecraft/network/protocol/configuration/ServerConfigurationPacketListener;disconnect(Lnet/minecraft/network/chat/Component;)V"))
    private void aether$pass(ServerConfigurationPacketListener listener, Component reason) {
        Bridged.disconnectOrPass(listener, reason, RegistryDataMapNegotiation.TYPE);
    }
}
