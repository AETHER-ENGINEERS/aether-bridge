package dev.aetherengineers.companion;

import com.simibubi.create.content.contraptions.AbstractContraptionEntity;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import net.minecraft.core.BlockPos;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.network.protocol.game.ClientboundMoveEntityPacket;
import net.minecraft.network.protocol.game.ClientboundRemoveEntitiesPacket;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

/**
 * Create sends a contraption's blocks to clients through its own channel, which bridge players don't have. So for
 * each bridge player the companion shows every block of a nearby contraption as a client-only falling-block entity
 * (a vanilla entity the bridge already translates), placed where Create says that block is now, and moved with it.
 * Only bridge players get these entities; nothing changes in the world. Isolated in its own class so the companion
 * loads without Create.
 */
final class ContraptionMirror {
    private ContraptionMirror() {}

    private static final double RANGE = 96;
    private static int nextId = 0x7E000000;

    private static final class Shown {
        final int contraption;
        final List<int[]> ids = new ArrayList<>(); // fake entity id per block
        final List<BlockPos> local = new ArrayList<>();
        final List<Vec3> last = new ArrayList<>();
        Shown(int contraption) { this.contraption = contraption; }
    }

    /** Per bridge player: contraption entity id → what we showed. */
    private static final Map<UUID, Map<Integer, Shown>> shown = new HashMap<>();
    private static int tick;

    static void tick(MinecraftServer server) {
        if ((tick++ & 1) != 0) return; // ten times a second
        for (ServerPlayer p : server.getPlayerList().getPlayers()) {
            if (((BridgeConnection) p.connection.getConnection()).aether$identity() == null) continue;
            Map<Integer, Shown> mine = shown.computeIfAbsent(p.getUUID(), k -> new HashMap<>());
            var near = p.serverLevel().getEntitiesOfClass(AbstractContraptionEntity.class, new AABB(p.blockPosition()).inflate(RANGE));
            var alive = new java.util.HashSet<Integer>();
            for (AbstractContraptionEntity c : near) {
                if (c.getContraption() == null) continue;
                alive.add(c.getId());
                Shown s = mine.get(c.getId());
                if (s == null) {
                    s = new Shown(c.getId());
                    for (var e : c.getContraption().getBlocks().entrySet()) {
                        if (e.getValue().state().isAir()) continue;
                        int id = nextId++;
                        Vec3 at = place(c, e.getKey());
                        p.connection.send(new ClientboundAddEntityPacket(id, UUID.randomUUID(), at.x, at.y, at.z, 0, 0,
                                EntityType.FALLING_BLOCK, Block.getId(e.getValue().state()), Vec3.ZERO, 0));
                        s.ids.add(new int[] {id});
                        s.local.add(e.getKey());
                        s.last.add(at);
                    }
                    mine.put(c.getId(), s);
                    continue;
                }
                for (int i = 0; i < s.ids.size(); i++) {
                    Vec3 at = place(c, s.local.get(i));
                    Vec3 d = at.subtract(s.last.get(i));
                    if (d.lengthSqr() < 1e-6) continue;
                    if (Math.abs(d.x) > 7.9 || Math.abs(d.y) > 7.9 || Math.abs(d.z) > 7.9) {
                        // Too far for a relative move: show it again where it is.
                        int id = s.ids.get(i)[0];
                        p.connection.send(new ClientboundRemoveEntitiesPacket(id));
                        p.connection.send(new ClientboundAddEntityPacket(id, UUID.randomUUID(), at.x, at.y, at.z, 0, 0,
                                EntityType.FALLING_BLOCK, Block.getId(c.getContraption().getBlocks().get(s.local.get(i)).state()), Vec3.ZERO, 0));
                    } else {
                        p.connection.send(new ClientboundMoveEntityPacket.Pos(s.ids.get(i)[0],
                                (short) Math.round(d.x * 4096), (short) Math.round(d.y * 4096), (short) Math.round(d.z * 4096), false));
                    }
                    s.last.set(i, at);
                }
            }
            for (var it = mine.entrySet().iterator(); it.hasNext(); ) {
                var e = it.next();
                if (alive.contains(e.getKey())) continue;
                int[] ids = e.getValue().ids.stream().mapToInt(a -> a[0]).toArray();
                if (ids.length > 0) p.connection.send(new ClientboundRemoveEntitiesPacket(ids));
                it.remove();
            }
        }
        shown.keySet().removeIf(u -> server.getPlayerList().getPlayer(u) == null);
    }

    /** Where a contraption block's falling-block entity goes: the block's centre, moved down to its base. */
    private static Vec3 place(AbstractContraptionEntity c, BlockPos local) {
        Vec3 centre = c.toGlobalVector(Vec3.atCenterOf(local), 1.0f);
        return centre.subtract(0, 0.5, 0);
    }
}
