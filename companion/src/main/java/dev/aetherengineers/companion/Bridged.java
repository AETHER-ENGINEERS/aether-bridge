package dev.aetherengineers.companion;

import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.configuration.ServerConfigurationPacketListener;
import net.minecraft.server.network.ConfigurationTask;
import net.neoforged.neoforge.common.extensions.ICommonPacketListener;

/** Helpers for the mixins that let bridge players past NeoForge's checks for NeoForge clients. */
public final class Bridged {
    private Bridged() {}

    public static boolean isBridge(ServerConfigurationPacketListener listener) {
        var connection = ((ICommonPacketListener) listener).getConnection();
        return ((BridgeConnection) connection).aether$identity() != null;
    }

    /**
     * Instead of turning a bridge player away for lacking a mod's data maps, enums or feature flags (the bridge
     * translates what the server sends, so it doesn't need them), finish the check and carry on.
     */
    public static void disconnectOrPass(ServerConfigurationPacketListener listener, Component reason, ConfigurationTask.Type task) {
        if (isBridge(listener)) {
            AetherCompanion.LOG.debug("Aether Bridge player passes {}: {}", task.id(), reason.getString());
            listener.finishCurrentTask(task);
        } else {
            listener.disconnect(reason);
        }
    }
}
