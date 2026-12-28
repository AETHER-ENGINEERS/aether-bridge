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
            Files.writeString(dir.resolve("crafting_recipes.json"), GSON.toJson(recipes(server)));
            JsonArray levels = new JsonArray();
            for (var level : server.getAllLevels()) {
                JsonObject o = new JsonObject();
                o.addProperty("name", level.dimension().location().toString());
                o.addProperty("min_y", level.dimensionType().minY());
                o.addProperty("height", level.dimensionType().height());
                o.addProperty("effects", level.dimensionType().effectsLocation().toString());
                o.addProperty("skylight", level.dimensionType().hasSkyLight());
                levels.add(o);
            }
            Files.writeString(dir.resolve("levels.json"), GSON.toJson(levels));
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

    /** Shaped and shapeless crafting recipes: item IDs each ingredient accepts, and the result. */
    private static JsonArray recipes(MinecraftServer server) {
        JsonArray out = new JsonArray();
        var access = server.registryAccess();
        for (var holder : server.getRecipeManager().getAllRecipesFor(net.minecraft.world.item.crafting.RecipeType.CRAFTING)) {
            var r = holder.value();
            JsonObject o = new JsonObject();
            if (r instanceof net.minecraft.world.item.crafting.ShapedRecipe s) {
                o.addProperty("type", "shaped");
                o.addProperty("width", s.getWidth());
                o.addProperty("height", s.getHeight());
            } else if (r instanceof net.minecraft.world.item.crafting.ShapelessRecipe) {
                o.addProperty("type", "shapeless");
            } else {
                continue; // special recipes (fireworks, banners, …) are worked out by the server
            }
            var result = r.getResultItem(access);
            if (result.isEmpty()) continue;
            o.addProperty("id", holder.id().toString());
            JsonArray ings = new JsonArray();
            for (var ing : r.getIngredients()) {
                JsonArray alts = new JsonArray();
                for (var st : ing.getItems()) alts.add(BuiltInRegistries.ITEM.getId(st.getItem()));
                ings.add(alts);
            }
            o.add("ingredients", ings);
            o.addProperty("result", BuiltInRegistries.ITEM.getId(result.getItem()));
            o.addProperty("count", result.getCount());
            out.add(o);
        }
        return out;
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
