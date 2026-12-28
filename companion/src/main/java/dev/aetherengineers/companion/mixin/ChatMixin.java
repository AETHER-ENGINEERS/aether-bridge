package dev.aetherengineers.companion.mixin;

import dev.aetherengineers.companion.BridgeConnection;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.SignedMessageChain;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * Bedrock players have no Mojang chat key, so with {@code enforce-secure-profile=true} their chat would be refused.
 * For bridge players only, chat is taken unsigned (the server's own unsigned decoder, without the enforcement).
 * Java players keep signed chat; Java clients show bridge players' messages as not secure.
 */
@Mixin(ServerGamePacketListenerImpl.class)
public class ChatMixin {
    @Shadow private SignedMessageChain.Decoder signedMessageDecoder;

    @Inject(method = "<init>", at = @At("RETURN"))
    private void aether$unsignedChat(MinecraftServer server, Connection connection, ServerPlayer player, CommonListenerCookie cookie, CallbackInfo ci) {
        if (((BridgeConnection) connection).aether$identity() != null) {
            signedMessageDecoder = SignedMessageChain.Decoder.unsigned(player.getUUID(), () -> false);
        }
    }
}
