package dev.aetherengineers.companion;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.nio.file.Files;
import java.nio.file.Path;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.server.MinecraftServer;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;

/** Writes the server's network IDs for the bridge: block states, items, entity types, biomes, dimensions. */
final class Export {
    private static final Gson GSON = new GsonBuilder().disableHtmlEscaping().create();

    static void write(MinecraftServer server, Path dir) {
        try {
            Files.createDirectories(dir);
            JsonArray states = new JsonArray();
            for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
                JsonObject o = new JsonObject();
                o.addProperty("id", Block.getId(s));
                o.addProperty("name", BuiltInRegistries.BLOCK.getKey(s.getBlock()).toString());
                JsonObject props = new JsonObject();
                for (Property<?> p : s.getProperties()) props.addProperty(p.getName(), value(s, p));
                o.add("props", props);
                states.add(o);
            }
            Files.writeString(dir.resolve("blockstates.json"), GSON.toJson(states));
            Files.writeString(dir.resolve("items.json"), GSON.toJson(ids(BuiltInRegistries.ITEM)));
            Files.writeString(dir.resolve("entity_types.json"), GSON.toJson(ids(BuiltInRegistries.ENTITY_TYPE)));
            Files.writeString(dir.resolve("data_component_types.json"), GSON.toJson(ids(BuiltInRegistries.DATA_COMPONENT_TYPE)));
            Files.writeString(dir.resolve("menu_types.json"), GSON.toJson(ids(BuiltInRegistries.MENU)));
            Files.writeString(dir.resolve("sound_events.json"), GSON.toJson(ids(BuiltInRegistries.SOUND_EVENT)));
            Files.writeString(dir.resolve("particle_types.json"), GSON.toJson(ids(BuiltInRegistries.PARTICLE_TYPE)));
            var access = server.registryAccess();
            Files.writeString(dir.resolve("biomes.json"), GSON.toJson(ids(access.registryOrThrow(Registries.BIOME))));
            JsonArray dims = new JsonArray();
            var dimTypes = access.registryOrThrow(Registries.DIMENSION_TYPE);
            dimTypes.entrySet().forEach(e -> {
                JsonObject o = new JsonObject();
                o.addProperty("id", dimTypes.getId(e.getValue()));
                o.addProperty("name", e.getKey().location().toString());
                o.addProperty("min_y", e.getValue().minY());
                o.addProperty("height", e.getValue().height());
                dims.add(o);
            });
            Files.writeString(dir.resolve("dimension_types.json"), GSON.toJson(dims));
            AetherCompanion.LOG.info("Aether Companion exported {} block states to {}", states.size(), dir);
        } catch (Exception e) {
            AetherCompanion.LOG.error("Aether Companion couldn't write its export", e);
        }
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    private static String value(BlockState s, Property p) {
        return p.getName(s.getValue(p));
    }

    private static <T> JsonArray ids(Registry<T> r) {
        JsonArray a = new JsonArray();
        for (T t : r) {
            JsonObject o = new JsonObject();
            o.addProperty("id", r.getId(t));
            o.addProperty("name", r.getKey(t).toString());
            a.add(o);
        }
        return a;
    }
}
