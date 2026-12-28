package dev.aetherengineers.companion.mixin;

import com.mojang.authlib.GameProfile;
import dev.aetherengineers.companion.AetherCompanion;
import dev.aetherengineers.companion.BridgeConnection;
import dev.aetherengineers.companion.BridgeIdentity;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.login.ServerboundHelloPacket;
import net.minecraft.server.network.ServerLoginPacketListenerImpl;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * A connection the bridge vouched for skips Mojang's session check (a Bedrock player has no Java account): the
 * player gets the profile the bridge named, and login carries on as usual from there.
 */
@Mixin(ServerLoginPacketListenerImpl.class)
public abstract class LoginMixin {
    @Shadow @Final Connection connection;
    @Shadow String requestedUsername;

    @Shadow
    abstract void startClientVerification(GameProfile profile);

    @Inject(method = "handleHello", at = @At("HEAD"), cancellable = true)
    private void aether$bridgeLogin(ServerboundHelloPacket packet, CallbackInfo ci) {
        BridgeIdentity id = ((BridgeConnection) connection).aether$identity();
        if (id == null) return;
        String name = id.javaName(AetherCompanion.namePrefix());
        requestedUsername = name;
        AetherCompanion.LOG.info("Aether Bridge player {} (Bedrock {}) logging in", name, id.name());
        startClientVerification(new GameProfile(id.uuid(), name));
        ci.cancel();
    }
}
