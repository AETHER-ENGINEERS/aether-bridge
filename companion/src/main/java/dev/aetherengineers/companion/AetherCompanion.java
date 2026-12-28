package dev.aetherengineers.companion;

import com.mojang.logging.LogUtils;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.SecureRandom;
import java.util.HexFormat;
import net.neoforged.bus.api.EventPriority;
import net.neoforged.bus.api.IEventBus;
import net.neoforged.fml.common.Mod;
import net.neoforged.neoforge.common.NeoForge;
import net.neoforged.neoforge.event.server.ServerStartedEvent;
import org.slf4j.Logger;

/**
 * Aether Companion. Files live in {@code aether-companion/} in the server folder:
 * {@code secret.txt} (made on first start; give it to the bridge, keep it private), {@code settings.properties},
 * and {@code export/} (registries for the bridge, rewritten on every start).
 */
@Mod("aether_companion")
public final class AetherCompanion {
    public static final Logger LOG = LogUtils.getLogger();
    public static final Path DIR = Path.of("aether-companion");
    private static BridgeTokens tokens;
    private static String namePrefix = ".";

    public AetherCompanion(IEventBus modBus) {
        try {
            Files.createDirectories(DIR);
            Path secretFile = DIR.resolve("secret.txt");
            if (!Files.exists(secretFile)) {
                byte[] s = new byte[32];
                new SecureRandom().nextBytes(s);
                Files.writeString(secretFile, HexFormat.of().formatHex(s) + System.lineSeparator());
                LOG.info("Aether Companion made a new bridge secret in {}. Give it to the bridge; keep it private.", secretFile);
            }
            tokens = new BridgeTokens(HexFormat.of().parseHex(Files.readString(secretFile).trim()));
            Path settings = DIR.resolve("settings.properties");
            if (!Files.exists(settings)) {
                Files.writeString(settings, "# Prefix for bridge players' names on this server (keeps them apart from Java names).\nnamePrefix=.\n");
            }
            var p = new java.util.Properties();
            try (var r = Files.newBufferedReader(settings)) {
                p.load(r);
            }
            namePrefix = p.getProperty("namePrefix", ".");
        } catch (IOException e) {
            throw new IllegalStateException("Aether Companion can't set up " + DIR.toAbsolutePath(), e);
        }
        NeoForge.EVENT_BUS.addListener(EventPriority.NORMAL, false, ServerStartedEvent.class, e -> Export.write(e.getServer(), DIR.resolve("export")));
        if (net.neoforged.fml.ModList.get().isLoaded("create")) {
            NeoForge.EVENT_BUS.addListener(EventPriority.NORMAL, false, net.neoforged.neoforge.event.tick.ServerTickEvent.Post.class,
                    e -> ContraptionMirror.tick(e.getServer()));
            LOG.info("Aether Companion mirrors Create contraptions to bridge players.");
        }
    }

    public static BridgeTokens tokens() {
        return tokens;
    }

    public static String namePrefix() {
        return namePrefix;
    }
}
