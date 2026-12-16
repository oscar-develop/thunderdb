// Sample data for MongoDB: a `tienda` (shop) database with customers, orders and notices.
// Usage: Get-Content dev/seed-mongo.js | docker exec -i thunderdb-dev-mongo-1 mongosh --quiet
const db2 = db.getSiblingDB("tienda");
db2.dropDatabase();

const ciudades = ["Barcelona", "Madrid", "Lleida", "Valencia", "Girona", "Sevilla", "Bilbao"];
const nombres = ["Laura", "Marc", "Núria", "Pablo", "Aina", "Jordi", "Lucía", "Pau", "Marta", "Hugo"];
const etiquetas = ["vip", "nuevo", "moroso", "empresa", "newsletter"];

const clientes = [];
for (let i = 0; i < 500; i++) {
  const doc = {
    nombre: nombres[i % nombres.length] + " " + (i + 1),
    email: "cliente" + (i + 1) + "@ejemplo.com",
    edad: 18 + ((i * 7) % 60),
    activo: i % 5 !== 0,
    alta: new Date(Date.UTC(2020 + (i % 6), i % 12, 1 + (i % 28))),
    direccion: { ciudad: ciudades[i % ciudades.length], cp: String(8000 + i), pais: "ES" },
    etiquetas: etiquetas.filter((_, j) => (i + j) % 3 === 0),
    saldo: NumberDecimal(((i * 37) % 10000) / 100 + ""),
  };
  if (i % 4 === 0) doc.telefono = "+34 600 " + String(100000 + i).slice(-6);
  clientes.push(doc);
}
const ids = db2.clientes.insertMany(clientes).insertedIds;

const productos = ["Teclado", "Ratón", "Monitor", "Portátil", "Auriculares", "Webcam", "Silla"];
const pedidos = [];
for (let i = 0; i < 2000; i++) {
  const lineas = [];
  for (let j = 0; j <= i % 3; j++) {
    lineas.push({ producto: productos[(i + j) % productos.length], cantidad: 1 + (j % 3), precio: 9.95 + ((i + j) % 40) * 5 });
  }
  pedidos.push({
    cliente: ids[i % 500],
    fecha: new Date(Date.UTC(2026, i % 12, 1 + (i % 28), i % 24)),
    estado: ["pendiente", "enviado", "entregado", "cancelado"][i % 4],
    lineas: lineas,
    total: lineas.reduce((s, l) => s + l.cantidad * l.precio, 0),
  });
}
db2.pedidos.insertMany(pedidos);
db2.pedidos.createIndex({ cliente: 1, fecha: -1 });
db2.pedidos.createIndex({ estado: 1 });
db2.clientes.createIndex({ email: 1 }, { unique: true });

db2.createCollection("avisos", {
  validator: {
    $jsonSchema: {
      bsonType: "object",
      required: ["from", "subject", "status"],
      properties: {
        from: { bsonType: "string" },
        subject: { bsonType: "string" },
        status: { enum: ["OK", "ERROR"] },
      },
    },
  },
});
const avisos = [];
for (let i = 0; i < 50; i++) {
  avisos.push({
    from: "no-reply@ejemplo.com",
    mailId: UUID().toString("hex"),
    status: i % 7 === 0 ? "ERROR" : "OK",
    subject: ["Error de validación", "Copia terminada", "Informe diario"][i % 3],
    time: new Date(Date.UTC(2026, 9, 17, 13, 39, i)),
    to: ["equipo" + (i % 3) + "@ejemplo.com"],
  });
}
db2.avisos.insertMany(avisos);
db2.createView("pedidos_enviados", "pedidos", [{ $match: { estado: "enviado" } }]);
print("tienda: " + db2.clientes.countDocuments() + " clientes, " + db2.pedidos.countDocuments() + " pedidos");
