package dev.aetherengineers.companion;

import java.util.ArrayList;
import java.util.List;
import net.minecraft.core.NonNullList;
import net.minecraft.core.component.DataComponents;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.StringTag;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientboundContainerSetContentPacket;
import net.minecraft.network.protocol.game.ClientboundContainerSetSlotPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket;
import net.minecraft.network.protocol.game.ClientboundSetEquipmentPacket;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.component.CustomData;
import com.mojang.datafixers.util.Pair;

/**
 * Item stacks as bridge players receive them. A Java stack carries typed data components, mods add their own, and
 * the bridge can't read (or even step over) one it doesn't know. So for bridge connections each stack goes out as its
 * item and count with one component, {@code minecraft:custom_data}: the original custom data (OneMoment's marks stay
 * intact) plus an {@code aether} tag with what Bedrock shows: name, lore, damage, max damage, glint. The server keeps
 * the real stacks; the bridge never sends a stack back as the truth.
 */
public final class BridgeItems {
    private BridgeItems() {}

    public static ItemStack simplify(ItemStack s) {
        if (s.isEmpty()) return ItemStack.EMPTY;
        ItemStack out = new ItemStack(s.getItemHolder(), s.getCount());
        // A new stack's patch is empty: only what's set below goes on the wire (defaults are the item's own).
        CompoundTag tag = s.getOrDefault(DataComponents.CUSTOM_DATA, CustomData.EMPTY).copyTag();
        CompoundTag a = new CompoundTag();
        if (s.has(DataComponents.CUSTOM_NAME) || s.has(DataComponents.ITEM_NAME)) a.putString("name", s.getHoverName().getString());
        var lore = s.get(DataComponents.LORE);
        if (lore != null && !lore.lines().isEmpty()) {
            ListTag l = new ListTag();
            lore.lines().forEach(line -> l.add(StringTag.valueOf(line.getString())));
            a.put("lore", l);
        }
        if (s.isDamageableItem()) {
            a.putInt("damage", s.getDamageValue());
            a.putInt("max_damage", s.getMaxDamage());
        }
        if (s.hasFoil()) a.putBoolean("glint", true);
        tag.put("aether", a);
        out.set(DataComponents.CUSTOM_DATA, CustomData.of(tag));
        return out;
    }

    /** The same packet with simplified stacks, or the packet itself when it carries none. */
    public static Packet<?> rewrite(Packet<?> p) {
        if (p instanceof ClientboundContainerSetContentPacket c) {
            NonNullList<ItemStack> items = NonNullList.withSize(c.getItems().size(), ItemStack.EMPTY);
            for (int i = 0; i < items.size(); i++) items.set(i, simplify(c.getItems().get(i)));
            return new ClientboundContainerSetContentPacket(c.getContainerId(), c.getStateId(), items, simplify(c.getCarriedItem()));
        }
        if (p instanceof ClientboundContainerSetSlotPacket c) {
            return new ClientboundContainerSetSlotPacket(c.getContainerId(), c.getStateId(), c.getSlot(), simplify(c.getItem()));
        }
        if (p instanceof ClientboundSetEquipmentPacket c) {
            List<Pair<net.minecraft.world.entity.EquipmentSlot, ItemStack>> slots = new ArrayList<>();
            c.getSlots().forEach(pair -> slots.add(Pair.of(pair.getFirst(), simplify(pair.getSecond()))));
            return new ClientboundSetEquipmentPacket(c.getEntity(), slots);
        }
        if (p instanceof ClientboundSetEntityDataPacket c) {
            boolean any = c.packedItems().stream().anyMatch(v -> v.serializer() == EntityDataSerializers.ITEM_STACK);
            if (!any) return p;
            List<SynchedEntityData.DataValue<?>> values = new ArrayList<>();
            for (var v : c.packedItems()) {
                if (v.serializer() == EntityDataSerializers.ITEM_STACK) {
                    values.add(new SynchedEntityData.DataValue<>(v.id(), EntityDataSerializers.ITEM_STACK, simplify((ItemStack) v.value())));
                } else {
                    values.add(v);
                }
            }
            return new ClientboundSetEntityDataPacket(c.id(), values);
        }
        return p;
    }
}
