-- Seed for tests/mysql.rs, on a disposable MySQL or MariaDB server, as root:
--   mysql -h 127.0.0.1 -P 3306 -u root < tests/mysql_seed.sql
create database if not exists db_connect_test;
create database if not exists reports;
create user if not exists 'db_connect'@'%' identified by 'db_connect';
grant all on *.* to 'db_connect'@'%' with grant option;
use db_connect_test;
drop view if exists big_orders;
drop table if exists orders, customers, notes;
drop procedure if exists recent_orders;
drop function if exists order_total;
create table customers (id int primary key auto_increment, name varchar(100) not null, email varchar(200), joined date, credit decimal(10,2) default 0.00, avatar blob, active bit(1) default b'1') comment 'People who buy';
create table orders (id int primary key auto_increment, customer_id int, total decimal(10,2), placed datetime default current_timestamp, status enum('new','paid','sent') default 'new', constraint orders_customer foreign key (customer_id) references customers(id), index orders_by_customer (customer_id), check (total >= 0));
create table notes (body text);
create view big_orders as select * from orders where total > 100;
insert into customers (name, email, joined, credit, avatar) values ('Ada', 'ada@example.test', '2026-01-02', 12.50, x'CAFE'), ('Grace', null, '2026-01-03', 0, null), ('Linus', 'linus@example.test', null, 99.99, null);
insert into orders (customer_id, total, placed, status) values (1, 10.50, '2026-02-01 09:30:00', 'paid'), (1, 199.00, '2026-02-02 10:00:00', 'new'), (2, 75.25, '2026-02-03 11:15:00', 'sent'), (3, 5.00, null, 'new');
insert into notes values ('first note'), ('second note'), ('second note');
create trigger orders_touch before update on orders for each row set new.placed = coalesce(new.placed, now());
create procedure recent_orders(in since date) select * from orders where placed >= since;
create function order_total(c int) returns decimal(10,2) deterministic reads sql data return (select sum(total) from orders where customer_id = c);
